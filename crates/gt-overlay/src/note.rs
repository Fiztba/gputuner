//! The note after a profile's shortcut: which profile it was, at the lower
//! edge of the screen in front, for a moment. In a game nothing else shows
//! that the keys did something.

use std::time::{Duration, Instant};

use gt_platform::front::{self, Area};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

use crate::draw::Painter;
use crate::view::Panel;
use crate::when;
use crate::window::Window;

/// How long it stands.
const DONE: Duration = Duration::from_millis(1_500);
/// How long it stands when the profile was refused.
const REFUSED: Duration = Duration::from_secs(4);
/// Its distance from the lower edge, in the design's pixels.
const ABOVE: f32 = 96.0;

/// The note.
pub struct Note {
    window: Window,
    painter: Painter,
    until: Option<Instant>,
}

/// The screen of the program in front, or the first one.
fn screen() -> Area {
    front::front().map(|front| front.screen).unwrap_or_else(|| {
        // SAFETY: plain questions.
        let (right, bottom) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        Area { left: 0, top: 0, right, bottom }
    })
}

/// Where a picture of this size goes. Pure.
fn place(screen: &Area, picture: (u32, u32), scale: f32) -> (i32, i32) {
    let left = (screen.left + screen.right - picture.0 as i32) / 2;
    (left, screen.bottom - (ABOVE * scale).round() as i32 - picture.1 as i32)
}

impl Note {
    /// In a window of its own.
    pub fn new(window: Window) -> Self {
        Self { window, painter: Painter::default(), until: None }
    }

    /// Shows `text` in place of what stood there.
    pub fn show(&mut self, text: &str, refused: bool) {
        let (screen, why) = (screen(), refused.then_some("not applied"));
        let scale = when::scale(&screen, 1.0);
        let panel = Panel::Note { text: text.to_owned(), refused: why };
        let shown = self.painter.draw(&panel, scale).and_then(|picture| {
            let at = place(&screen, (picture.width, picture.height), scale);
            self.window.show(&picture, at)
        });
        // One that cannot be drawn is not missed.
        self.until = shown.is_ok().then(|| Instant::now() + if refused { REFUSED } else { DONE });
    }

    /// Takes it away when its time is over. Says after how many
    /// milliseconds that is.
    pub fn look(&mut self) -> Option<u32> {
        let left = self.until?.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.window.hide();
            self.until = None;
            return None;
        }
        Some(left.as_millis() as u32 + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stands_in_the_middle_above_the_lower_edge() {
        let screen = Area { left: 0, top: 0, right: 2560, bottom: 1440 };
        assert_eq!(place(&screen, (160, 60), 4.0 / 3.0), (1200, 1440 - 128 - 60));
        let left = Area { left: -1920, top: 100, right: 0, bottom: 1180 };
        assert_eq!(place(&left, (120, 44), 1.0), (-1020, 1180 - 96 - 44));
    }
}
