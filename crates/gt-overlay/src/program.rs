//! The background program: the overlay, and beside it the icon with its
//! menu, the profiles' shortcuts and what is told of tunes that were lost
//! ("The tray icon and profile shortcuts" in `docs/ARCHITECTURE.md`).
//! Either can be on without the other; with both off it ends.

use std::time::{Duration, Instant, SystemTime};

use crate::icon::Icon;
use crate::keys::Keys;
use crate::note::Note;
use crate::open;
use crate::overlay::{Overlay, KEYS};
use crate::own::{Fate, Own};
use crate::settings::{Files, TraySettings, TrayState};
use crate::switch::{Outcome, Seen, Switcher, Wish};
use crate::tray::{self, Before, Does, Line, Notice, NOT_TUNED};
use crate::window::{Handler, Home, Touch, FROM_ICON};

/// How long the menu waits for the service before it shows what it said
/// last.
const MENU_WAITS: Duration = Duration::from_millis(250);
/// How old the tip may be before the pointer on the icon asks for a new one.
const TIP_IS_NEW: Duration = Duration::from_secs(1);
/// How long the shortcuts rest at most: the window that asked for it may be
/// gone.
const MOST_PAUSE: Duration = Duration::from_secs(30);

/// The parts a program is made of.
pub struct Parts {
    /// The user's files.
    pub files: Files,
    /// The overlay.
    pub overlay: Overlay,
    /// The icon's choices.
    pub tray: TraySettings,
    /// The thread that asks the service.
    pub switcher: Switcher,
    /// The note after a shortcut.
    pub note: Note,
    /// This program's file.
    pub own: Option<Own>,
    /// Whether this account may apply a profile.
    pub may_tune: bool,
}

/// The program.
pub struct Program {
    parts: Parts,
    state: TrayState,
    /// What the file holds.
    kept: TrayState,
    icon: Option<Icon>,
    /// What each shortcut does; the first has the number after the
    /// overlay's.
    bound: Vec<Wish>,
    seen: Seen,
    before: Before,
    /// When the shortcuts were told to rest.
    paused: Option<Instant>,
    /// When the pointer last asked for a new tip.
    looked: Option<Instant>,
}

/// The number of a profile's shortcut.
fn number(index: usize) -> i32 {
    KEYS + 1 + index as i32
}

/// The shortcuts that are to be taken, and what each does. What the file
/// should not hold is passed over. Pure.
fn wanted(tray: &TraySettings, may_tune: bool) -> Vec<(String, Keys, Wish)> {
    if !tray.enabled || !may_tune {
        return Vec::new();
    }
    let profiles = tray.shortcuts.iter().map(|one| (&one.keys, Wish::Profile(one.profile.clone(), None)));
    let not_tuned = tray.not_tuned.iter().map(|keys| (keys, Wish::NotTuned(None)));
    let accepted = |(text, wish): (&String, Wish)| Some((text.clone(), Keys::of(text)?, wish));
    profiles.chain(not_tuned).filter_map(accepted).collect()
}

/// What went wrong with something the user has just asked for.
fn refusal(outcome: &Outcome) -> Option<Notice> {
    let title = match &outcome.name {
        Some(name) => format!("{name} was not applied"),
        None => "The tune was not put back".to_owned(),
    };
    Some(Notice { title, text: outcome.refused.clone()? })
}

impl Program {
    /// Puts it together. Nothing is shown before it begins.
    pub fn new(parts: Parts) -> Self {
        let state = parts.files.tray_state();
        Self {
            parts,
            kept: state.clone(),
            state,
            icon: None,
            bound: Vec::new(),
            seen: Seen::default(),
            before: Before::default(),
            paused: None,
            looked: None,
        }
    }

    /// Whether it is to end because its file was replaced or removed. A new
    /// build that does not start is tried again at the next look.
    fn gives_way(&mut self) -> bool {
        self.parts.own.as_mut().is_some_and(|own| match own.look() {
            Fate::Same => false,
            Fate::Replaced => own.start_new(),
            Fate::Gone => true,
        })
    }

    fn keep(&mut self) {
        if self.state != self.kept {
            self.parts.files.keep_tray(&self.state);
            self.kept = self.state.clone();
        }
    }

    /// Takes the profiles' shortcuts, in place of the ones before, and
    /// remembers those another program holds.
    fn take_keys(&mut self, home: &Home) {
        for index in 0..self.bound.len() {
            home.take_keys(number(index), None);
        }
        self.bound.clear();
        self.state.taken.clear();
        for (text, keys, wish) in wanted(&self.parts.tray, self.parts.may_tune) {
            if home.take_keys(number(self.bound.len()), Some(keys)) {
                self.bound.push(wish);
            } else {
                self.state.taken.push(text);
            }
        }
        self.keep();
    }

    /// Gives every shortcut back, or takes them again.
    fn rest(&mut self, home: &Home, paused: bool) {
        self.paused = paused.then(Instant::now);
        if paused {
            for index in 0..=self.bound.len() {
                home.take_keys(KEYS + index as i32, None);
            }
        } else {
            self.parts.overlay.take_keys(home);
            self.take_keys(home);
        }
    }

    /// Shows the icon or takes it away, as chosen.
    fn choose_tray(&mut self, home: &Home) {
        let on = self.parts.tray.enabled;
        if on && self.icon.is_none() {
            self.icon = Some(Icon::new(home.handle(), FROM_ICON));
        } else if !on {
            self.icon = None;
            // What happens without the icon is not told when it is back.
            self.state.told = None;
        }
        self.parts.switcher.switch(on);
        self.take_keys(home);
    }

    /// The tip for what is known now, and whether there is a dot.
    fn dress(&mut self, dot: bool) {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let tip = tray::tip(&self.seen, now.as_millis() as u64);
        if let Some(icon) = &mut self.icon {
            icon.set(&tip, dot);
        }
    }

    fn open(&mut self) {
        self.dress(false);
        open::window();
    }

    /// What there is to tell of `seen`, and marks it as told.
    fn incidents(&mut self) -> Vec<Notice> {
        if !self.seen.connected {
            return Vec::new();
        }
        let first = self.state.told.is_none();
        let told = self.state.told.get_or_insert_default();
        let notices = tray::news(&self.seen, told, &mut self.before);
        // What was there before the icon is known already.
        if first { Vec::new() } else { notices }
    }
}

impl Handler for Program {
    fn begin(&mut self, home: &Home) {
        self.parts.overlay.take_keys(home);
        self.choose_tray(home);
    }

    fn look(&mut self, home: &Home) -> Option<u32> {
        if self.gives_way() {
            return None;
        }
        if let Some(settings) = self.parts.files.changed() {
            self.parts.overlay.choose(settings, home);
        }
        if let Some(settings) = self.parts.files.tray_changed() {
            self.parts.tray = settings;
            self.choose_tray(home);
        }
        if !self.parts.overlay.settings().enabled && !self.parts.tray.enabled {
            return None;
        }
        if self.paused.is_some_and(|since| since.elapsed() >= MOST_PAUSE) {
            self.rest(home, false);
        }
        if let Some(icon) = &mut self.icon {
            icon.show();
        }
        let next = self.parts.overlay.look(&self.parts.files);
        Some(self.parts.note.look().map_or(next, |note| next.min(note)))
    }

    fn keys(&mut self, _: &Home, pressed: i32) {
        if pressed == KEYS {
            return self.parts.overlay.switch();
        }
        if let Some(wish) = usize::try_from(pressed - KEYS - 1).ok().and_then(|index| self.bound.get(index)) {
            self.parts.switcher.wish(wish.clone(), true);
        }
    }

    fn icon(&mut self, _: &Home, touch: Touch) {
        match touch {
            Touch::Click => self.open(),
            Touch::Over if self.looked.is_none_or(|last| last.elapsed() >= TIP_IS_NEW) => {
                self.looked = Some(Instant::now());
                self.parts.switcher.look();
            }
            Touch::Over => {}
        }
    }

    fn menu(&mut self, _: &Home) -> Vec<Line> {
        self.seen = self.parts.switcher.now(MENU_WAITS);
        self.dress(false);
        let parts = &self.parts;
        let overlay = parts.files.writes().then_some(parts.overlay.settings().enabled);
        tray::menu(&self.seen, &parts.tray, overlay, parts.may_tune)
    }

    fn chosen(&mut self, home: &Home, does: Does) -> bool {
        match does {
            Does::Open => self.open(),
            Does::Switch(wish) => self.parts.switcher.wish(wish, false),
            Does::Overlay => {
                let mut settings = *self.parts.overlay.settings();
                settings.enabled = !settings.enabled;
                if self.parts.files.choose(&settings) {
                    self.parts.overlay.choose(settings, home);
                }
            }
            Does::Exit => return false,
        }
        true
    }

    fn news(&mut self, _: &Home) {
        let (seen, outcomes) = self.parts.switcher.news();
        self.seen = seen;
        if self.icon.is_none() {
            return;
        }
        for outcome in outcomes.iter().filter(|outcome| outcome.by_keys) {
            let name = outcome.name.as_deref().unwrap_or(NOT_TUNED);
            self.parts.note.show(name, outcome.refused.is_some());
        }
        let refused: Vec<_> = outcomes.iter().filter_map(refusal).collect();
        let incidents = self.incidents();
        self.keep();
        // The refusal says what the incident it left would say again.
        let mut notices = if refused.is_empty() { incidents } else { refused };
        // The window says it itself.
        if !notices.is_empty() && open::is_in_front() {
            notices.clear();
        }
        let dot = self.icon.as_ref().is_some_and(Icon::has_dot) || !notices.is_empty();
        self.dress(dot);
        for notice in &notices {
            self.icon.iter().for_each(|icon| icon.tell(notice));
        }
    }

    fn taskbar(&mut self, home: &Home) {
        // Made anew: it may have come with another resolution.
        if let Some(before) = self.icon.take() {
            let dot = before.has_dot();
            drop(before);
            self.icon = Some(Icon::new(home.handle(), FROM_ICON));
            self.dress(dot);
            self.icon.iter_mut().for_each(Icon::show);
        }
    }

    fn pause(&mut self, home: &Home, paused: bool) {
        self.rest(home, paused);
    }
}

#[cfg(test)]
#[path = "program_tests.rs"]
mod tests;
