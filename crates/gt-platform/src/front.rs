//! The program whose window is in front, for the overlay and for
//! `gputuner frames` ("Milestone 5: the overlay" in
//! `docs/ARCHITECTURE.md`). Only asks Windows about the window; nothing of
//! the program itself is opened but its name.
//!
//! References (Microsoft Learn): `GetForegroundWindow`,
//! `GetWindowThreadProcessId`, `GetClassNameW`, `FindWindowExW`,
//! `GetWindowRect`, `GetClientRect`, `ClientToScreen`,
//! `MonitorFromWindow`, `GetMonitorInfoW`,
//! `GetWindowLongW` and "Window Styles",
//! `SHQueryUserNotificationState`.

use std::path::PathBuf;

use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, GWL_STYLE, WS_CAPTION,
};

use crate::process::ProcessWatch;

/// A rectangle on the desktop, in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    /// The left edge.
    pub left: i32,
    /// The top edge.
    pub top: i32,
    /// One past the right edge.
    pub right: i32,
    /// One past the bottom edge.
    pub bottom: i32,
}

impl Area {
    fn of(r: RECT) -> Self {
        Self { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }

    /// Whether `other` lies wholly inside this one.
    pub fn covers(&self, other: &Area) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

/// The program in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Front {
    /// Its process id.
    pub pid: u32,
    /// Where its window is.
    pub window: Area,
    /// Where the window's contents are: without its title and its edges.
    pub inside: Area,
    /// The screen the window is on, or most of it.
    pub screen: Area,
    /// Whether the window has the whole screen to itself, as a game's or a
    /// film's does; never for an ordinary window made as large as it goes.
    pub full_screen: bool,
}

/// Whether a window of this place and style fills its screen. Pure.
fn fills(window: &Area, screen: &Area, style: u32) -> bool {
    window.covers(screen) && style & WS_CAPTION.0 != WS_CAPTION.0
}

/// The windows of the desktop itself, and of what Windows shows over it.
const SHELL: [&str; 5] =
    ["Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow", "ForegroundStaging"];

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the buffer is writable for its length, which the call is told
    // by the slice; a window that has gone gives 0.
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0).min(name.len())])
}

fn pid_of(window: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: `pid` is a writable u32 that outlives the call; a window that
    // has gone gives 0.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    (thread != 0 && pid != 0).then_some(pid)
}

/// The program in front now, or `None` when it is the desktop, or changes
/// while it is asked about.
pub fn front() -> Option<Front> {
    // SAFETY: takes nothing; null when no window is in front.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return None;
    }
    let class = class_of(window);
    if SHELL.contains(&class.as_str()) {
        return None;
    }
    let mut pid = pid_of(window)?;
    if class == "ApplicationFrameWindow" {
        // A store app's frame belongs to Windows; the app's own window is
        // inside it.
        // SAFETY: the parent may have gone, which gives an error; the class
        // name is a constant.
        let inner = unsafe {
            FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None)
        };
        pid = inner.ok().and_then(pid_of).unwrap_or(pid);
    }
    let mut place = RECT::default();
    // SAFETY: `place` is writable and outlives the call.
    unsafe { GetWindowRect(window, &mut place) }.ok()?;
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the monitor is the one nearest to the window, never null with
    // this flag; `info` says its own size and outlives the call.
    let known = unsafe {
        GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info)
    };
    if !known.as_bool() {
        return None;
    }
    // SAFETY: the out pointers are to locals that outlive the calls.
    let inside = unsafe {
        let (mut corner, mut size) = (POINT::default(), RECT::default());
        GetClientRect(window, &mut size).ok()?;
        ClientToScreen(window, &mut corner).ok().ok()?;
        Area {
            left: corner.x,
            top: corner.y,
            right: corner.x + size.right,
            bottom: corner.y + size.bottom,
        }
    };
    // SAFETY: a plain query; 0 for a window that has gone.
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) } as u32;
    let (window, screen) = (Area::of(place), Area::of(info.rcMonitor));
    Some(Front { pid, window, inside, screen, full_screen: fills(&window, &screen, style) })
}

/// The program file of process `pid`, or `None` when Windows would not say.
pub fn program_of(pid: u32) -> Option<PathBuf> {
    ProcessWatch::open(pid).ok()?.image_path()
}

/// Whether a Direct3D program has a screen to itself in exclusive mode,
/// where no other window can be seen.
pub fn exclusive() -> bool {
    // SAFETY: takes nothing and gives a value.
    let state = unsafe { SHQueryUserNotificationState() };
    state.is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area { left: 0, top: 0, right: 1920, bottom: 1080 };
    const POPUP: u32 = 0x9000_0000;
    const ORDINARY: u32 = 0x14cf_0000;

    #[test]
    fn a_game_fills_its_screen_and_an_ordinary_window_never_does() {
        assert!(fills(&SCREEN, &SCREEN, POPUP));
        // A borderless window a little larger than the screen.
        let larger = Area { left: -1, top: -1, right: 1921, bottom: 1081 };
        assert!(fills(&larger, &SCREEN, POPUP));
        // Made as large as it goes, with the taskbar hidden.
        assert!(!fills(&larger, &SCREEN, ORDINARY));
        let shorter = Area { bottom: 1040, ..SCREEN };
        assert!(!fills(&shorter, &SCREEN, POPUP));
        // On the second screen, to the left of the first.
        let second = Area { left: -2560, top: 0, right: 0, bottom: 1440 };
        assert!(!fills(&SCREEN, &second, POPUP) && fills(&second, &second, POPUP));
    }

    #[test]
    fn whatever_is_in_front_can_be_asked_about() {
        // Only reads. There may be nothing in front: a locked screen, say.
        if let Some(front) = front() {
            assert_ne!(front.pid, 0);
            assert!(front.screen.right > front.screen.left);
            assert!(front.inside.right >= front.inside.left);
        }
        let _ = exclusive();
    }

    #[test]
    fn a_program_is_named_by_its_file() {
        let me = program_of(std::process::id()).unwrap();
        assert_eq!(me.file_name(), std::env::current_exe().unwrap().file_name());
        assert_eq!(program_of(0xffff_fff3), None);
    }
}
