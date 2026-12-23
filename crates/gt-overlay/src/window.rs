//! The overlay's window: one layered window, above the others, that lets
//! the mouse through and never takes the focus. It is a plain window with
//! this app's name, in the list of windows and in recordings of the screen
//! like any other, and it stays that way: nothing here hides it.
//!
//! Everything happens on its timer: once a second while nothing is shown,
//! four times a second otherwise.
//!
//! References (Microsoft Learn): "Window Features" (layered windows),
//! "Extended Window Styles", `UpdateLayeredWindow`, `CreateDIBSection`,
//! `SetWindowPos`, `RegisterHotKey`, `SetTimer`,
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
    RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, SetTimer, SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST, MSG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, ULW_ALPHA, WM_DESTROY,
    WM_HOTKEY, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::draw::Picture;

/// The window's class.
const CLASS: PCWSTR = w!("GPUTuner2.Overlay");
/// The window's title, as lists of windows show it.
const TITLE: PCWSTR = w!("GPUTuner overlay");

/// What the program does with its window's messages.
pub trait Handler {
    /// The window has been made, and is hidden.
    fn begin(&mut self, window: &Window);
    /// The timer came round. Says after how many milliseconds it is to come
    /// again, or `None` to end the overlay.
    fn look(&mut self, window: &Window) -> Option<u32>;
    /// The shortcut was pressed.
    fn shortcut(&mut self, window: &Window);
}

thread_local! {
    /// The program, for the window procedure, which gets only a handle.
    static HANDLER: RefCell<Option<Box<dyn Handler>>> = const { RefCell::new(None) };
}

/// The window. Belongs to the thread that made it.
#[derive(Clone, Copy)]
pub struct Window(HWND);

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

    /// Takes Ctrl+Shift+`key` as the shortcut, in place of the one before.
    /// False when another program holds it.
    pub fn take_shortcut(&self, key: Option<u32>) -> bool {
        const ID: i32 = 1;
        // SAFETY: plain calls on this thread's own window. Giving back a
        // shortcut that is not held fails, which is as good.
        unsafe {
            let _ = UnregisterHotKey(Some(self.0), ID);
            key.is_none_or(|key| {
                let with = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
                RegisterHotKey(Some(self.0), ID, with, key).is_ok()
            })
        }
    }

    /// Windows' handle of it.
    #[cfg(test)]
    pub fn handle(&self) -> Option<HWND> {
        Some(self.0)
    }

    fn next_look(&self, ms: u32) {
        // SAFETY: a timer of this thread's own window; one of the same
        // number is replaced.
        unsafe { SetTimer(Some(self.0), 1, ms, None) };
    }

    /// Lets the program do `act`, unless it is at it already.
    fn with(&self, act: impl FnOnce(&mut dyn Handler, &Window)) {
        HANDLER.with(|handler| {
            if let Ok(mut handler) = handler.try_borrow_mut() {
                if let Some(handler) = handler.as_mut() {
                    act(handler.as_mut(), self);
                }
            }
        });
    }

    fn look(&self) {
        let mut next = None;
        self.with(|handler, window| next = handler.look(window));
        match next {
            Some(ms) => self.next_look(ms),
            // SAFETY: this thread's own window; its end ends the program.
            None => drop(unsafe { DestroyWindow(self.0) }),
        }
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => Window(window).look(),
        WM_HOTKEY => {
            // The program in front may be a new one since the last look.
            Window(window).look();
            Window(window).with(|handler, window| handler.shortcut(window));
            // What the shortcut changed is seen at once.
            Window(window).look();
        }
        // SAFETY: ends this thread's own message loop.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // SAFETY: the message is passed on as it came. Closing the window
        // destroys it there.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

/// Makes the window, hidden, and runs until it is closed.
pub fn run(handler: Box<dyn Handler>) -> Result<()> {
    // SAFETY: the class and the title are constants; the procedure lives as
    // long as the program; `message` is a local that outlives the loop.
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let extended = WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_NOACTIVATE
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW;
        HANDLER.with(|held| *held.borrow_mut() = Some(handler));
        let window = CreateWindowExW(
            extended,
            CLASS,
            TITLE,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        )?;
        Window(window).with(|handler, window| handler.begin(window));
        Window(window).next_look(1);
        let mut message = MSG::default();
        // -1 is a failure, and ends it as 0 does.
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        HANDLER.with(|held| held.borrow_mut().take());
    }
    Ok(())
}
