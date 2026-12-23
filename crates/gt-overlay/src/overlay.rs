//! Puts the parts together: what is in front, whether to show, what the
//! service says, the picture, the window.

use gt_platform::front;

use crate::draw::Painter;
use crate::own::{Fate, Own};
use crate::settings::{Files, Settings, State};
use crate::view::panel;
use crate::when::{self, When};
use crate::window::{Handler, Window};
use crate::worker::{Found, Want, Worker};

/// How often it looks while it has nothing to show, in milliseconds.
const IDLE_MS: u32 = 1_000;
/// How often while it follows a program.
const BUSY_MS: u32 = 250;

/// The program.
pub struct Overlay {
    files: Files,
    settings: Settings,
    state: State,
    /// What the file holds.
    kept: State,
    painter: Painter,
    worker: Worker,
    when: When,
    shown: bool,
    own: Option<Own>,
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
    /// With the choices the user has made; `None` when they have not
    /// switched it on.
    pub fn new(
        mut files: Files,
        painter: Painter,
        worker: Worker,
        own: Option<Own>,
    ) -> Option<Self> {
        let settings = files.changed().filter(|settings| settings.enabled)?;
        let state = files.state();
        let kept = state.clone();
        let (when, shown) = (When::default(), false);
        Some(Self { files, settings, state, kept, painter, worker, when, shown, own })
    }

    /// Takes the shortcut that was chosen, and remembers when it could not.
    fn take_shortcut(&mut self, window: &Window) {
        self.state.shortcut_taken = !window.take_shortcut(self.settings.shortcut.key());
    }

    /// Whether it is to end because its program was replaced or removed. A
    /// new build that does not start is tried again at the next look.
    fn gives_way(&mut self) -> bool {
        self.own.as_mut().is_some_and(|own| match own.look() {
            Fate::Same => false,
            Fate::Replaced => own.start_new(),
            Fate::Gone => true,
        })
    }

    fn keep(&mut self) {
        if self.state != self.kept {
            self.files.keep(&self.state);
            self.kept = self.state.clone();
        }
    }
}

impl Handler for Overlay {
    fn begin(&mut self, window: &Window) {
        self.take_shortcut(window);
        self.keep();
    }

    fn look(&mut self, window: &Window) -> Option<u32> {
        if self.gives_way() {
            return None;
        }
        if let Some(settings) = self.files.changed() {
            let before = std::mem::replace(&mut self.settings, settings);
            if !settings.enabled {
                return None;
            }
            if before.shortcut != settings.shortcut {
                self.take_shortcut(window);
            }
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
        self.keep();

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
                    window.show(&picture, at).is_ok()
                })
        });
        if self.shown && !shown {
            window.hide();
        }
        self.shown = shown;
        Some(if doing.follow.is_some() { BUSY_MS } else { IDLE_MS })
    }

    fn shortcut(&mut self, _: &Window) {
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
mod tests;
