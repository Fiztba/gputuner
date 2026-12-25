//! The icon in the notification area: its picture, its tip and its
//! notifications.
//!
//! References (Microsoft Learn): `Shell_NotifyIconW`, `NOTIFYICONDATAW`,
//! "Notifications and the Notification Area", "Taskbar" (the
//! `TaskbarCreated` message), `LoadImageW`, `GetIconInfo`, `GetDIBits`,
//! `CreateIconIndirect`.

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE,
    NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, FindWindowW, GetIconInfo, LoadIconW, LoadImageW, HICON,
    ICONINFO, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXSMICON,
};

use crate::tray::Notice;

/// The icon's number in this program's resources (`build.rs`).
const RESOURCE: usize = 1;
/// Its number among this program's icons.
const NUMBER: u32 = 1;

/// Four bytes a pixel, blue first, rows from the top.
struct Pixels {
    size: i32,
    bytes: Vec<u8>,
}

/// Puts a dot into the lower right corner, with a rim that parts it from
/// the icon: something went wrong, and nobody has looked since. Pure.
fn with_dot(mut pixels: Pixels) -> Pixels {
    let size = pixels.size as f32;
    let (radius, rim) = (size * 0.25, size * 0.07);
    let middle = size - radius - rim * 0.5;
    for (index, pixel) in pixels.bytes.chunks_exact_mut(4).enumerate() {
        let (x, y) = (index as i32 % pixels.size, index as i32 / pixels.size);
        let away = (x as f32 + 0.5 - middle).hypot(y as f32 + 0.5 - middle);
        // How much of the pixel lies inside a circle of this radius.
        let inside = |radius: f32| (radius - away + 0.5).clamp(0.0, 1.0);
        let clear = 1.0 - inside(radius + rim);
        for byte in pixel.iter_mut() {
            *byte = (f32::from(*byte) * clear) as u8;
        }
        let dot = inside(radius);
        if dot > 0.0 {
            // The window's colour of attention.
            for (byte, colour) in pixel.iter_mut().zip([0x4e, 0xc1, 0xf2, 0xff]) {
                *byte = (colour as f32 * if colour == 0xff { dot } else { 1.0 }) as u8;
            }
        }
    }
    pixels
}

/// The bytes of an icon's picture; `None` when it cannot be read as one.
fn pixels_of(icon: HICON) -> Option<Pixels> {
    // SAFETY: plain calls; both bitmaps `GetIconInfo` makes are released
    // here, and `bytes` has room for the rows `info` describes.
    unsafe {
        let mut parts = ICONINFO::default();
        GetIconInfo(icon, &mut parts).ok()?;
        let mut shape = BITMAP::default();
        let room = std::mem::size_of::<BITMAP>() as i32;
        let shape_at = Some(std::ptr::from_mut(&mut shape).cast());
        let known = GetObjectW(HGDIOBJ::from(parts.hbmColor), room, shape_at) == room;
        let size = shape.bmWidth;
        let found = (known && size == shape.bmHeight && (8..=256).contains(&size)).then(|| {
            let mut info = rows(size);
            let mut bytes = vec![0u8; (size * size * 4) as usize];
            let screen = GetDC(None);
            let to = Some(bytes.as_mut_ptr().cast());
            let read = GetDIBits(screen, parts.hbmColor, 0, size as u32, to, &mut info, DIB_RGB_COLORS);
            ReleaseDC(None, screen);
            (read == size).then_some(Pixels { size, bytes })
        });
        let _ = DeleteObject(parts.hbmColor.into());
        let _ = DeleteObject(parts.hbmMask.into());
        found.flatten()
    }
}

/// Rows of four bytes a pixel, from the top.
fn rows(size: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn icon_of(pixels: &Pixels) -> Option<HICON> {
    let mask = vec![0u8; ((pixels.size + 15) / 16 * 2 * pixels.size) as usize];
    // SAFETY: both arrays hold the rows their sizes say; the bitmaps are
    // released here, after the icon took a copy of each.
    unsafe {
        let bytes = Some(pixels.bytes.as_ptr().cast());
        let colour = CreateBitmap(pixels.size, pixels.size, 1, 32, bytes);
        let mask = CreateBitmap(pixels.size, pixels.size, 1, 1, Some(mask.as_ptr().cast()));
        let parts = ICONINFO { fIcon: true.into(), hbmColor: colour, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&parts).ok();
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// The icon in the size the taskbar shows it in.
fn load() -> HICON {
    // SAFETY: plain calls with constants; a window that is not there gives
    // no resolution, and then the system's is taken.
    unsafe {
        let bar = FindWindowW(windows::core::w!("Shell_TrayWnd"), None).map_or(0, |bar| GetDpiForWindow(bar));
        let dpi = if bar == 0 { GetDpiForSystem() } else { bar };
        let size = GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16);
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let name = PCWSTR(RESOURCE as *const u16);
        LoadImageW(module, name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|found| HICON(found.0))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

/// Fills a field of Windows' with `text`, cut with an ellipsis where it is
/// too long, and ended with a zero.
fn fill(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    field.fill(0);
    let whole = text.encode_utf16().count() <= room;
    let (mut at, most) = (0, if whole { room } else { room - 1 });
    for letter in text.chars() {
        let mut units = [0; 2];
        let units = letter.encode_utf16(&mut units);
        if at + units.len() > most {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    if !whole {
        field[at] = 0x2026;
    }
}

/// The icon.
pub struct Icon {
    window: HWND,
    message: u32,
    plain: HICON,
    dotted: HICON,
    /// Windows has it.
    shown: bool,
    tip: String,
    dot: bool,
}

impl Icon {
    /// An icon whose events go to `window` as `message`. Not shown yet.
    pub fn new(window: HWND, message: u32) -> Self {
        let plain = load();
        let dotted = pixels_of(plain).map(with_dot).and_then(|with| icon_of(&with));
        Self {
            window,
            message,
            plain,
            dotted: dotted.unwrap_or(plain),
            shown: false,
            tip: "GPUTuner".to_owned(),
            dot: false,
        }
    }

    fn send(&self, what: NOTIFY_ICON_MESSAGE, notice: Option<&Notice>) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: NUMBER,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: self.message,
            hIcon: if self.dot { self.dotted } else { self.plain },
            ..Default::default()
        };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        fill(&mut data.szTip, &self.tip);
        if let Some(notice) = notice {
            data.uFlags |= NIF_INFO;
            data.dwInfoFlags = NIIF_NONE | NIIF_RESPECT_QUIET_TIME;
            fill(&mut data.szInfoTitle, &notice.title);
            fill(&mut data.szInfo, &notice.text);
        }
        // SAFETY: `data` is filled as its size says and outlives the call.
        unsafe { Shell_NotifyIconW(what, &data).as_bool() }
    }

    /// Puts it into the notification area, unless it is there. At sign-in
    /// there may be no taskbar yet: it is tried again at the next look.
    pub fn show(&mut self) {
        if !self.shown {
            self.shown = self.send(NIM_ADD, None);
            if self.shown {
                self.send(NIM_SETVERSION, None);
            }
        }
    }

    /// What the pointer on it shows, and whether it has the dot.
    pub fn set(&mut self, tip: &str, dot: bool) {
        if self.tip != tip || self.dot != dot {
            (self.tip, self.dot) = (tip.to_owned(), dot);
            if self.shown {
                self.send(NIM_MODIFY, None);
            }
        }
    }

    /// Whether it has the dot.
    pub fn has_dot(&self) -> bool {
        self.dot
    }

    /// Shows a notification.
    pub fn tell(&self, notice: &Notice) {
        if self.shown {
            self.send(NIM_MODIFY, Some(notice));
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.shown {
            self.send(NIM_DELETE, None);
        }
        // SAFETY: both are this value's own; one that Windows shares is
        // left as it is by this call.
        unsafe {
            if self.dotted != self.plain {
                let _ = DestroyIcon(self.dotted);
            }
            let _ = DestroyIcon(self.plain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_with_an_ellipsis_and_never_inside_a_letter() {
        let filled = |text: &str| {
            let mut field = [7u16; 8];
            fill(&mut field, text);
            String::from_utf16(&field).unwrap().trim_end_matches('\0').to_owned()
        };
        assert_eq!(filled("Quiet"), "Quiet");
        assert_eq!(filled("Everyda"), "Everyda");
        assert_eq!(filled("Everyday"), "Everyd…");
        assert_eq!(filled("Every😀😀"), "Every…");
    }

    #[test]
    fn the_dot_is_in_the_corner_and_leaves_the_rest() {
        let size = 16;
        let plain = || Pixels { size, bytes: vec![100; (size * size * 4) as usize] };
        let dotted = with_dot(plain());
        let at = |x: i32, y: i32| {
            let from = ((y * size + x) * 4) as usize;
            <[u8; 4]>::try_from(&dotted.bytes[from..from + 4]).unwrap()
        };
        assert_eq!(at(11, 11), [0x4e, 0xc1, 0xf2, 0xff]);
        assert_eq!(at(0, 0), [100; 4]);
        assert_eq!(at(3, 12), [100; 4]);
        // The rim between the two is clear.
        assert!((0..16).any(|x| at(x, 11)[3] < 40));
    }

    #[test]
    fn an_icon_can_be_read_dotted_and_made_again() {
        // SAFETY: a shared icon of Windows'.
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap();
        let pixels = pixels_of(icon).expect("an icon with colours");
        let made = icon_of(&with_dot(pixels)).expect("an icon again");
        assert!(pixels_of(made).is_some());
        // SAFETY: made above.
        unsafe { DestroyIcon(made) }.unwrap();
    }
}
