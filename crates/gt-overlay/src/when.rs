//! When the overlay is shown, and over which program. Pure: what is in
//! front and what was remembered go in, what to do comes out.
//!
//! It shows itself over a program whose window fills its screen and which
//! presents frames. The shortcut shows or hides it over whatever is in
//! front, and that choice is remembered for the program: a game in a window
//! gets it that way, and a film player loses it.

use gt_platform::front::{Area, Front};

use crate::settings::{Corner, State};

/// Fewer frames than this in a second are not a game.
pub const GAME_FPS: f64 = 10.0;

/// The room left around the overlay, in the design's pixels.
const MARGIN: f32 = 16.0;

/// The program the overlay is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// Its process id.
    pub pid: u32,
    /// Its file with the path, in lower case; empty when Windows would not
    /// say, and then nothing is remembered for it.
    pub program: String,
    /// It has been seen presenting frames. Kept while it lives: a loading
    /// screen without frames does not take the overlay away.
    presented: bool,
}

/// What to do until the next look.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doing {
    /// The program to ask readings about.
    pub follow: Option<u32>,
    /// Where the overlay is shown; `None` for hidden.
    pub over: Option<Front>,
}

/// Decides, and holds what it needs between two looks.
#[derive(Debug, Default)]
pub struct When {
    game: Option<Game>,
}

impl When {
    /// The program the overlay is about, the last one while another is in
    /// front.
    pub fn game(&self) -> Option<&Game> {
        self.game.as_ref()
    }

    /// One look. `name` gives a program's file; `fps` is the frame rate of
    /// the program followed last, by its process id.
    pub fn look(
        &mut self,
        front: Option<Front>,
        exclusive: bool,
        state: &State,
        fps: Option<(u32, f64)>,
        name: impl FnOnce(u32) -> Option<String>,
    ) -> Doing {
        let Some(front) = front else { return Doing::default() };
        let known = self.game.take_if(|game| game.pid == front.pid);
        let mut game = known.unwrap_or_else(|| Game {
            pid: front.pid,
            program: name(front.pid).unwrap_or_default().to_lowercase(),
            presented: false,
        });
        let switched = state.switched(&game.program).filter(|_| !game.program.is_empty());
        let wanted = switched.unwrap_or(front.full_screen);
        if fps.is_some_and(|(pid, fps)| pid == game.pid && fps >= GAME_FPS) {
            game.presented = true;
        }
        // By hand it is shown over anything; by itself only over a game.
        let shown = wanted && !exclusive && (switched == Some(true) || game.presented);
        let follow = wanted.then_some(game.pid);
        self.game = Some(game);
        Doing { follow, over: shown.then_some(front) }
    }
}

/// What the shortcut does with the program in front: the other of what is
/// seen now. Nothing without a program to remember it for.
pub fn switch(state: &mut State, game: &Game, shown: bool) {
    if !game.program.is_empty() {
        state.switch(&game.program, !shown);
    }
}

/// How many pixels one of the design's is on a screen of this height.
pub fn scale(screen: &Area, size: f32) -> f32 {
    let height = (screen.bottom - screen.top).max(1) as f32;
    (height / 1080.0).clamp(0.6, 4.0) * size
}

/// Where the picture's top left corner goes: into `corner` of the program's
/// contents, as far as they are on the screen.
pub fn place(front: &Front, corner: Corner, picture: (u32, u32), scale: f32) -> (i32, i32) {
    let (screen, inside) = (&front.screen, &front.inside);
    // A window without contents, which there should not be, is its screen.
    let seen = if inside.right > inside.left && inside.bottom > inside.top {
        Area {
            left: inside.left.max(screen.left),
            top: inside.top.max(screen.top),
            right: inside.right.min(screen.right),
            bottom: inside.bottom.min(screen.bottom),
        }
    } else {
        *screen
    };
    let margin = (MARGIN * scale).round() as i32;
    let (width, height) = (picture.0 as i32, picture.1 as i32);
    let (left, top) = (seen.left + margin, seen.top + margin);
    let (right, bottom) = (seen.right - margin - width, seen.bottom - margin - height);
    match corner {
        Corner::TopLeft => (left, top),
        Corner::TopRight => (right, top),
        Corner::BottomLeft => (left, bottom),
        Corner::BottomRight => (right, bottom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area { left: 0, top: 0, right: 2560, bottom: 1440 };

    fn full(pid: u32) -> Front {
        Front { pid, window: SCREEN, inside: SCREEN, screen: SCREEN, full_screen: true }
    }

    fn windowed(pid: u32) -> Front {
        let window = Area { left: 100, top: 100, right: 1400, bottom: 900 };
        let inside = Area { left: 108, top: 131, right: 1392, bottom: 892 };
        Front { pid, window, inside, screen: SCREEN, full_screen: false }
    }

    fn name(pid: u32) -> Option<String> {
        Some(format!(r"C:\Games\{pid}.exe"))
    }

    #[test]
    fn it_shows_itself_over_a_game_that_fills_the_screen() {
        let (mut when, state) = (When::default(), State::default());
        // Followed at once, shown when frames come.
        let doing = when.look(Some(full(7)), false, &state, None, name);
        assert_eq!(doing, Doing { follow: Some(7), over: None });
        // The frames of another program do not count, nor a slide show's.
        for fps in [(6, 60.0), (7, 2.0)] {
            assert_eq!(when.look(Some(full(7)), false, &state, Some(fps), name).over, None);
        }
        let doing = when.look(Some(full(7)), false, &state, Some((7, 60.0)), name);
        assert_eq!(doing, Doing { follow: Some(7), over: Some(full(7)) });
        // A loading screen changes nothing.
        let doing = when.look(Some(full(7)), false, &state, Some((7, 1.0)), name);
        assert_eq!(doing.over, Some(full(7)));
        // In exclusive full screen it could not be seen.
        let doing = when.look(Some(full(7)), true, &state, None, name);
        assert_eq!(doing, Doing { follow: Some(7), over: None });
        // The desktop, or another program that is an ordinary window.
        assert_eq!(when.look(None, false, &state, None, name), Doing::default());
        assert_eq!(when.game().map(|game| game.pid), Some(7));
        assert!(when.look(None, false, &state, None, name) == Doing::default());
        let back = when.look(Some(full(7)), false, &state, None, name);
        assert_eq!(back.over, Some(full(7)), "back in the game without waiting again");
        let doing = when.look(Some(windowed(8)), false, &state, Some((8, 60.0)), name);
        assert_eq!(doing, Doing::default());
    }

    #[test]
    fn the_shortcut_is_remembered_for_the_program() {
        let (mut when, mut state) = (When::default(), State::default());
        let doing = when.look(Some(windowed(8)), false, &state, None, name);
        assert_eq!(doing, Doing::default());
        switch(&mut state, when.game().unwrap(), doing.over.is_some());
        assert_eq!(state.switched(r"c:\games\8.exe"), Some(true));
        // Shown over anything, frames or not.
        let doing = when.look(Some(windowed(8)), false, &state, None, name);
        assert_eq!(doing, Doing { follow: Some(8), over: Some(windowed(8)) });
        // And off again, also over what it shows itself over.
        switch(&mut state, when.game().unwrap(), true);
        assert_eq!(when.look(Some(windowed(8)), false, &state, None, name), Doing::default());
        state.switch(r"c:\games\7.exe", false);
        let doing = when.look(Some(full(7)), false, &state, Some((7, 60.0)), name);
        assert_eq!(doing, Doing::default());
    }

    #[test]
    fn a_program_without_a_name_is_not_remembered() {
        let (mut when, mut state) = (When::default(), State::default());
        when.look(Some(windowed(8)), false, &state, None, |_| None);
        switch(&mut state, when.game().unwrap(), false);
        assert_eq!(state, State::default());
        let doing = when.look(Some(full(9)), false, &state, Some((9, 60.0)), |_| None);
        assert_eq!(doing.over, Some(full(9)));
    }

    #[test]
    fn it_stands_in_its_corner_and_grows_with_the_screen() {
        let at = |corner| place(&full(1), corner, (325, 279), 4.0 / 3.0);
        assert_eq!(at(Corner::TopLeft), (21, 21));
        assert_eq!(at(Corner::TopRight), (2560 - 21 - 325, 21));
        assert_eq!(at(Corner::BottomLeft), (21, 1440 - 21 - 279));
        assert_eq!(at(Corner::BottomRight), (2560 - 21 - 325, 1440 - 21 - 279));
        // In a window it stands inside the picture, not on the title.
        assert_eq!(place(&windowed(1), Corner::TopLeft, (244, 209), 1.0), (124, 147));
        // A window half off the screen.
        let mut front = windowed(1);
        front.inside = Area { left: -500, top: 131, right: 700, bottom: 892 };
        assert_eq!(place(&front, Corner::TopLeft, (244, 209), 1.0), (16, 147));
        assert_eq!(scale(&SCREEN, 1.0), 4.0 / 3.0);
        assert_eq!(scale(&Area { bottom: 2160, ..SCREEN }, 1.35), 2.7);
        assert_eq!(scale(&Area { bottom: 400, ..SCREEN }, 1.0), 0.6);
    }
}
