//! The program's windows. All of them belong to one thread.
//!
//! - [`Window`]: a layered window, above the others, that lets the mouse
//!   through and never takes the focus: the overlay, and the note after a
//!   shortcut. It is a plain window with this app's name, in the list of
//!   windows and in recordings of the screen like any other, and it stays
//!   that way: nothing here hides it.
//! - [`Home`]: a window that is never shown. The timer, the shortcuts and
//!   the icon belong to it, and what they say goes to the [`Handler`].
//!
//! The timer comes once a second while nothing is shown, and four times a
//! second while the overlay follows a game.
//!
//! References (Microsoft Learn): "Window Features" (layered windows),
//! "Extended Window Styles", `UpdateLayeredWindow`, `CreateDIBSection`,
//! `SetWindowPos`, `RegisterHotKey`, `SetTimer`, `Shell_NotifyIconW`
//! (the messages of version 4), `RegisterWindowMessageW`,
//! `SetProcessDpiAwarenessContext`.

use std::cell::RefCell;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows::Win32::UI::Shell::{NINF_KEY, NIN_BALLOONUSERCLICK, NIN_SELECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, HWND_TOPMOST, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_HIDE, ULW_ALPHA, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_DRAWITEM,
    WM_HOTKEY, WM_MEASUREITEM, WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::draw::Picture;
use crate::keys::Keys;
use crate::menu;
use crate::tray::{Does, Line};

/// The class of the windows that show a picture.
const PICTURES: PCWSTR = w!("GPUTuner2.Overlay");
/// The class of the window that is never shown. The app's window looks for
/// it to pause the shortcuts (`OverlayProgram.cs`).
const HOME: PCWSTR = w!("GPUTuner2.Background");
/// The message the app's window sends to it: 1 while a box waits for the
/// keys of a shortcut, 0 afterwards.
const PAUSE: PCWSTR = w!("GPUTuner2.Shortcuts");

/// The icon's events come as this message.
pub const FROM_ICON: u32 = WM_APP + 1;
/// The thread that asks the service has something new.
const NEWS: u32 = WM_APP + 2;

/// What the user does with the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// A click, or Enter: opens the window. So does a click on a
    /// notification.
    Click,
    /// The pointer is on it.
    Over,
}

/// What the program does with its windows' messages.
pub trait Handler {
    /// The hidden window has been made.
    fn begin(&mut self, home: &Home);
    /// The timer came round. Says after how many milliseconds it is to come
    /// again, or `None` to end the program.
    fn look(&mut self, home: &Home) -> Option<u32>;
    /// The shortcut with this number was pressed.
    fn keys(&mut self, _home: &Home, _number: i32) {}
    /// The icon was touched.
    fn icon(&mut self, _home: &Home, _touch: Touch) {}
    /// The icon's menu is wanted.
    fn menu(&mut self, _home: &Home) -> Vec<Line> {
        Vec::new()
    }
    /// A line of the menu was chosen. False to end the program.
    fn chosen(&mut self, _home: &Home, _does: Does) -> bool {
        true
    }
    /// The service said something new.
    fn news(&mut self, _home: &Home) {}
    /// Windows made its taskbar anew.
    fn taskbar(&mut self, _home: &Home) {}
    /// The shortcuts are to rest, or no longer.
    fn pause(&mut self, _home: &Home, _paused: bool) {}
}

thread_local! {
    /// The program, for the window procedure, which gets only a handle.
    static HANDLER: RefCell<Option<Box<dyn Handler>>> = const { RefCell::new(None) };
}

/// A window that shows a picture.
pub struct Window(HWND);

/// The hidden window. A copy is as good.
#[derive(Clone, Copy)]
pub struct Home(HWND);

/// A picture in the form windows are made of, with what it needs around it.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
}

impl Canvas {
    fn new(picture: &Picture) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: picture.width as i32,
                // Negative: the first row is the top one.
                biHeight: -(picture.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `info` outlives the call and describes rows of four bytes a
        // pixel, which have no padding, so the memory Windows gives is
        // `pixels.len()` bytes; it is written before anything else uses the
        // bitmap. Both handles are released once, in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut canvas = Self { dc, bitmap: HBITMAP::default() };
            let mut bits = std::ptr::null_mut();
            canvas.bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            std::ptr::copy_nonoverlapping(
                picture.pixels.as_ptr(),
                bits.cast::<u8>(),
                picture.pixels.len(),
            );
            Ok(canvas)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: the bitmap is not selected into the context any more, and
        // both are this value's own.
        unsafe {
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            let _ = DeleteDC(self.dc);
        }
    }
}

impl Window {
    /// Makes one, not shown yet, under a title for the lists of windows.
    pub fn new(title: PCWSTR) -> Result<Self> {
        let how = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        make(PICTURES, title, how).map(Self)
    }

    /// Shows `picture` with its top left corner at `at`, above every other
    /// window.
    pub fn show(&self, picture: &Picture, at: (i32, i32)) -> Result<()> {
        let canvas = Canvas::new(picture)?;
        let size = SIZE { cx: picture.width as i32, cy: picture.height as i32 };
        let (at, from) = (POINT { x: at.0, y: at.1 }, POINT::default());
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        // SAFETY: the window is this thread's; every pointer is to a local
        // that outlives its call; the bitmap leaves the context again before
        // both are released.
        unsafe {
            let before = SelectObject(canvas.dc, canvas.bitmap.into());
            let shown = UpdateLayeredWindow(
                self.0,
                None,
                Some(&at),
                Some(&size),
                Some(canvas.dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(canvas.dc, before);
            shown?;
        }
        self.raise()
    }

    /// Puts the window above the others again: a game that comes to the
    /// front may have put itself there.
    pub fn raise(&self) -> Result<()> {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: a plain call on this thread's own window.
        unsafe { SetWindowPos(self.0, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) }
    }

    /// Takes it off the screen.
    pub fn hide(&self) {
        // SAFETY: a plain call on this thread's own window.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Windows' handle of it.
    #[cfg(test)]
    pub fn handle(&self) -> Option<HWND> {
        Some(self.0)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: this thread's own window.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Home {
    /// Windows' handle of it.
    pub fn handle(&self) -> HWND {
        self.0
    }

    /// Takes `keys` for the whole of Windows as shortcut `number`, in place
    /// of the ones before. False when another program holds them.
    pub fn take_keys(&self, number: i32, keys: Option<Keys>) -> bool {
        // SAFETY: plain calls on this thread's own window. Giving back a
        // shortcut that is not held fails, which is as good.
        unsafe {
            let _ = UnregisterHotKey(Some(self.0), number);
            keys.is_none_or(|keys| {
                let part = |held, with| if held { with } else { HOT_KEY_MODIFIERS(0) };
                let with = part(keys.ctrl, MOD_CONTROL) | part(keys.alt, MOD_ALT);
                let with = with | part(keys.shift, MOD_SHIFT) | MOD_NOREPEAT;
                RegisterHotKey(Some(self.0), number, with, keys.key).is_ok()
            })
        }
    }

    /// A call for any thread that brings [`Handler::news`] about.
    pub fn teller(&self) -> impl Fn() + Send + 'static {
        let window = self.0 .0 as isize;
        move || {
            // SAFETY: a message to a window of this program; once that is
            // gone the call fails, which is as good.
            let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), NEWS, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Has the timer come after so many milliseconds.
    fn next_look(&self, ms: u32) {
        // SAFETY: a timer of this thread's own window; one of the same
        // number is replaced.
        unsafe { SetTimer(Some(self.0), 1, ms, None) };
    }

    /// Lets the program do `act`; `None` when it is at something already.
    fn with<T>(&self, act: impl FnOnce(&mut dyn Handler, &Home) -> T) -> Option<T> {
        HANDLER.with(|handler| {
            let mut handler = handler.try_borrow_mut().ok()?;
            Some(act(handler.as_mut()?.as_mut(), self))
        })
    }

    fn look(&self) {
        match self.with(|handler, home| handler.look(home)) {
            Some(Some(ms)) => self.next_look(ms),
            Some(None) => self.end(),
            // At something else: soon again.
            None => self.next_look(100),
        }
    }

    /// Ends the program.
    fn end(&self) {
        // SAFETY: this thread's own window; its end ends the message loop.
        let _ = unsafe { DestroyWindow(self.0) };
    }

    /// Shows the menu and does what is chosen. The program is free while it
    /// is open, so that the overlay goes on.
    fn menu(&self, at: (i32, i32)) {
        let lines = self.with(|handler, home| handler.menu(home)).unwrap_or_default();
        let chosen = menu::choose(self.0, &lines, at).and_then(|index| lines[index].does.clone());
        if let Some(does) = chosen {
            if self.with(|handler, home| handler.chosen(home, does)) == Some(false) {
                return self.end();
            }
        }
        self.look();
    }
}

/// The two halves of a message's word, as signed numbers.
fn halves(word: usize) -> (i32, i32) {
    (i32::from(word as u16 as i16), i32::from((word >> 16) as u16 as i16))
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let home = Home(window);
    match message {
        WM_TIMER => home.look(),
        WM_HOTKEY => {
            home.with(|handler, home| handler.keys(home, w.0 as i32));
            // What it changed is seen at once.
            home.look();
        }
        NEWS => drop(home.with(|handler, home| handler.news(home))),
        FROM_ICON => match halves(l.0 as usize).0 as u32 {
            WM_CONTEXTMENU => home.menu(halves(w.0)),
            KEY_SELECT | NIN_SELECT | NIN_BALLOONUSERCLICK => {
                home.with(|handler, home| handler.icon(home, Touch::Click));
            }
            WM_MOUSEMOVE => drop(home.with(|handler, home| handler.icon(home, Touch::Over))),
            _ => {}
        },
        // SAFETY: only this program's menu has lines this window draws, and
        // what is behind them outlives it.
        WM_MEASUREITEM if w.0 == 0 => unsafe { menu::measure(l) },
        // SAFETY: as above.
        WM_DRAWITEM if w.0 == 0 => unsafe { menu::draw(l) },
        WM_DESTROY => {
            // The icon goes while the window it belongs to is still there.
            drop(HANDLER.with(|held| held.try_borrow_mut().ok().and_then(|mut held| held.take())));
            // SAFETY: ends this thread's own message loop.
            unsafe { PostQuitMessage(0) }
        }
        other if other >= FIRST_REGISTERED && other == named(w!("TaskbarCreated")) => {
            home.with(|handler, home| handler.taskbar(home));
        }
        other if other >= FIRST_REGISTERED && other == named(PAUSE) => {
            home.with(|handler, home| handler.pause(home, w.0 == 1));
        }
        // SAFETY: the message is passed on as it came. Closing the window
        // destroys it there.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(1)
}

/// `NIN_KEYSELECT`: Enter or Space on the icon.
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
/// Messages with a name have a number from here on.
const FIRST_REGISTERED: u32 = 0xC000;

/// The number Windows gives a message of this name.
fn named(name: PCWSTR) -> u32 {
    // SAFETY: the name is a constant.
    unsafe { RegisterWindowMessageW(name) }
}

/// A window that only shows what it is given.
unsafe extern "system" fn picture(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the message is passed on as it came.
    unsafe { DefWindowProcW(window, message, w, l) }
}

type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// Makes known the two kinds of window; again is as good.
fn classes() -> Result<()> {
    let one = |name: PCWSTR, procedure: Procedure| {
        // SAFETY: the name is a constant; the procedure lives as long as the
        // program.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    };
    one(PICTURES, picture)?;
    one(HOME, procedure)
}

fn make(class: PCWSTR, title: PCWSTR, how: WINDOW_EX_STYLE) -> Result<HWND> {
    // SAFETY: the class and the title are constants.
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        CreateWindowExW(how, class, title, WS_POPUP, 0, 0, 0, 0, None, None, Some(module), None)
    }
}

/// Makes the hidden window and runs until it is closed. `program` is given
/// it, and makes what else it needs.
pub fn run(program: impl FnOnce(&Home) -> Result<Box<dyn Handler>>) -> Result<()> {
    classes()?;
    let home = Home(make(HOME, w!("GPUTuner background"), WS_EX_TOOLWINDOW)?);
    let handler = program(&home)?;
    HANDLER.with(|held| *held.borrow_mut() = Some(handler));
    home.with(|handler, home| handler.begin(home));
    home.next_look(1);
    let mut message = MSG::default();
    // SAFETY: `message` is a local that outlives the loop. -1 is a failure,
    // and ends it as 0 does.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    HANDLER.with(|held| held.borrow_mut().take());
    Ok(())
}
