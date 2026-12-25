//! The icon's menu: Windows' own, so that keys, the mouse and screen
//! readers work in it as in any other. Only its lines are drawn here, in
//! the taskbar's light or dark; with high contrast on, Windows draws them.
//!
//! References (Microsoft Learn): `TrackPopupMenuEx`, "Using Menus"
//! ("Creating Owner-Drawn Menu Items"), `MENUINFO`, "Exposing Owner-Drawn
//! Menu Items" (`MSAAMENUINFO`), `SystemParametersInfoForDpi`.

use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreateSolidBrush, DeleteObject, DrawTextW, FillRect, GetDC,
    GetTextExtentPoint32W, MonitorFromPoint, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT,
    LOGFONTW, MONITOR_DEFAULTTONEAREST, TRANSPARENT,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW, MSAAMENUINFO, MSAA_MENU_SIG};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, SystemParametersInfoForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetSystemMetrics, InsertMenuItemW, PostMessageW,
    SetForegroundWindow, SetMenuInfo, SystemParametersInfoW, TrackPopupMenuEx, HMENU, MENUINFO,
    MENUITEMINFOW, MFS_CHECKED, MFS_DEFAULT, MFS_DISABLED, MFS_ENABLED, MFT_OWNERDRAW,
    MFT_SEPARATOR, MFT_STRING, MIIM_DATA, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIM_BACKGROUND, MIM_STYLE, MNS_NOCHECK, NONCLIENTMETRICSW, SM_MENUDROPALIGNMENT,
    SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::tray::Line;

// The measures of the design, in pixels of a screen at 100 %.
const HEIGHT: i32 = 32;
const RULE: i32 = 9;
const LEFT: i32 = 36;
const BETWEEN: i32 = 28;
const RIGHT: i32 = 16;
const LEAST: i32 = 200;

/// "Segoe MDL2 Assets", CheckMark: in Windows 10 and 11.
const TICK: &str = "\u{E73E}";

const fn colour(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16)
}

/// The colours of the taskbar's light or dark, as the window's themes have
/// them.
struct Colours {
    ground: COLORREF,
    chosen: COLORREF,
    text: COLORREF,
    quiet: COLORREF,
    rule: COLORREF,
}

const DARK: Colours = Colours {
    ground: colour(0x2b2b2b),
    chosen: colour(0x404040),
    text: colour(0xffffff),
    quiet: colour(0xc8c8c8),
    rule: colour(0x4a4a4a),
};
const LIGHT: Colours = Colours {
    ground: colour(0xffffff),
    chosen: colour(0xebebeb),
    text: colour(0x1b1b1b),
    quiet: colour(0x5c5c5c),
    rule: colour(0xd0d0d0),
};

/// Whether the taskbar is light: Settings, Personalisation, Colours,
/// "Choose your default Windows mode". Dark where Windows does not say.
fn taskbar_is_light() -> bool {
    let (mut value, mut bytes) = (0u32, 4u32);
    // SAFETY: the names are constants; `value` has the four bytes `bytes`
    // says.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut value).cast()),
            Some(&mut bytes),
        )
    };
    read.is_ok() && value == 1
}

fn high_contrast() -> bool {
    let size = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    let mut found = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    let to = Some(std::ptr::from_mut(&mut found).cast());
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: `found` is writable and has the size it says.
    let asked = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, to, none) };
    asked.is_ok() && found.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// What the lines are drawn with, for a screen of one resolution.
struct Look {
    colours: &'static Colours,
    dpi: i32,
    font: HFONT,
    strong: HFONT,
    ticks: HFONT,
    ground: HBRUSH,
}

impl Look {
    fn new(dpi: u32, colours: &'static Colours) -> Self {
        let size = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let mut metrics = NONCLIENTMETRICSW { cbSize: size, ..Default::default() };
        let to = Some(std::ptr::from_mut(&mut metrics).cast());
        // SAFETY: `metrics` is writable and has the size it says; where the
        // call fails the font is Windows' choice. The font descriptions are
        // locals that outlive their calls.
        unsafe {
            let _ = SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, size, to, 0, dpi);
            let font = metrics.lfMenuFont;
            let strong = LOGFONTW { lfWeight: 600, ..font };
            let mut ticks = LOGFONTW { lfHeight: -scaled(12, dpi as i32), ..Default::default() };
            for (to, from) in ticks.lfFaceName.iter_mut().zip("Segoe MDL2 Assets".encode_utf16()) {
                *to = from;
            }
            Self {
                colours,
                dpi: dpi as i32,
                font: CreateFontIndirectW(&font),
                strong: CreateFontIndirectW(&strong),
                ticks: CreateFontIndirectW(&ticks),
                ground: CreateSolidBrush(colours.ground),
            }
        }
    }

    fn px(&self, design: i32) -> i32 {
        scaled(design, self.dpi)
    }

    fn font_of(&self, line: &Line) -> HFONT {
        if line.strong { self.strong } else { self.font }
    }

    fn width(&self, screen: HDC, text: &str, font: HFONT) -> i32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // SAFETY: the text and the size outlive the call; the font before
        // is put back.
        unsafe {
            let before = SelectObject(screen, font.into());
            let _ = GetTextExtentPoint32W(screen, &text, &mut size);
            SelectObject(screen, before);
        }
        size.cx
    }

    /// The size of a line.
    fn size(&self, line: &Line) -> (i32, i32) {
        if line.is_rule() {
            return (self.px(LEAST), self.px(RULE));
        }
        // SAFETY: the screen's own context, given back.
        let screen = unsafe { GetDC(None) };
        let mut width = self.px(LEFT) + self.width(screen, &line.text, self.font_of(line)) + self.px(RIGHT);
        if !line.keys.is_empty() {
            width += self.px(BETWEEN) + self.width(screen, &line.keys, self.font);
        }
        // SAFETY: as above.
        unsafe { ReleaseDC(None, screen) };
        (width.max(self.px(LEAST)), self.px(HEIGHT))
    }

    fn draw(&self, line: &Line, to: HDC, at: RECT, chosen: bool) {
        // SAFETY: `to` is Windows' for as long as the message lasts; every
        // object made here is released here, and what was selected before is
        // put back.
        unsafe {
            FillRect(to, &at, self.ground);
            let fill = |colour: COLORREF, part: RECT| {
                let brush = CreateSolidBrush(colour);
                FillRect(to, &part, brush);
                let _ = DeleteObject(brush.into());
            };
            if line.is_rule() {
                let top = (at.top + at.bottom) / 2;
                return fill(self.colours.rule, RECT { top, bottom: top + self.px(1).max(1), ..at });
            }
            if chosen && line.does.is_some() {
                let (x, y) = (self.px(4), self.px(1));
                let (left, right) = (at.left + x, at.right - x);
                let part = RECT { left, right, top: at.top + y, bottom: at.bottom - y };
                fill(self.colours.chosen, part);
            }
            SetBkMode(to, TRANSPARENT);
            let write = |text: &str, font: HFONT, quiet: bool, mut part: RECT, how| {
                let mut text: Vec<u16> = text.encode_utf16().collect();
                let before = SelectObject(to, font.into());
                SetTextColor(to, if quiet { self.colours.quiet } else { self.colours.text });
                DrawTextW(to, &mut text, &mut part, how | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
                SelectObject(to, before);
            };
            let from = RECT { left: at.left + self.px(LEFT), right: at.right - self.px(RIGHT), ..at };
            if line.ticked {
                write(TICK, self.ticks, false, RECT { right: from.left, ..at }, DT_CENTER);
            }
            write(&line.text, self.font_of(line), line.does.is_none(), from, DT_LEFT);
            // Windows reads an empty text all the same, and there is nothing there.
            if !line.keys.is_empty() {
                write(&line.keys, self.font, true, from, DT_RIGHT);
            }
        }
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        // SAFETY: all four are this value's own, and selected nowhere.
        unsafe {
            for font in [self.font, self.strong, self.ticks] {
                let _ = DeleteObject(font.into());
            }
            let _ = DeleteObject(self.ground.into());
        }
    }
}

fn scaled(design: i32, dpi: i32) -> i32 {
    (design * dpi + 48) / 96
}

/// What Windows hands back with each line it wants drawn. A screen reader
/// looks for the name at its beginning.
#[repr(C)]
struct Entry<'a> {
    name: MSAAMENUINFO,
    line: &'a Line,
    look: &'a Look,
}

/// Says how large a line is, for `WM_MEASUREITEM`.
///
/// # Safety
/// `l` is that message's, from a menu [`choose`] shows.
pub unsafe fn measure(l: LPARAM) {
    // SAFETY: by the caller, Windows' structure, and in it the address of an
    // `Entry` that outlives the menu.
    let (item, entry) = unsafe {
        let item = &mut *(l.0 as *mut MEASUREITEMSTRUCT);
        let entry = &*(item.itemData as *const Entry);
        (item, entry)
    };
    let (width, height) = entry.look.size(entry.line);
    (item.itemWidth, item.itemHeight) = (width as u32, height as u32);
}

/// Draws a line, for `WM_DRAWITEM`.
///
/// # Safety
/// As for [`measure`].
pub unsafe fn draw(l: LPARAM) {
    // SAFETY: as in `measure`.
    let (item, entry) = unsafe {
        let item = &*(l.0 as *const DRAWITEMSTRUCT);
        (item, &*(item.itemData as *const Entry))
    };
    let chosen = item.itemState.0 & ODS_SELECTED.0 != 0;
    entry.look.draw(entry.line, item.hDC, item.rcItem, chosen);
}

/// Its own handle, released with it.
struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: made by `choose`, and shown no more.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

/// Shows the menu at a place on the screen until something is chosen or it
/// is left. Returns the place of the chosen line in `lines`. Messages go on
/// meanwhile, `measure` and `draw` among them, through `window`.
pub fn choose(window: HWND, lines: &[Line], at: (i32, i32)) -> Option<usize> {
    let place = POINT { x: at.0, y: at.1 };
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: plain calls; both numbers are locals.
    unsafe {
        let screen = MonitorFromPoint(place, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    let look = Look::new(dpi, if taskbar_is_light() { &LIGHT } else { &DARK });
    let plain = high_contrast();
    let mut names: Vec<Vec<u16>> = lines
        .iter()
        .map(|line| {
            let keys = if line.keys.is_empty() { String::new() } else { format!("\t{}", line.keys) };
            // One that Windows draws takes a single & for a mark.
            let text = if plain { line.text.replace('&', "&&") } else { line.text.clone() };
            format!("{text}{keys}\0").encode_utf16().collect()
        })
        .collect();
    let entries: Vec<Entry> = lines
        .iter()
        .zip(&mut names)
        .map(|(line, name)| Entry {
            name: MSAAMENUINFO {
                dwMSAASignature: MSAA_MENU_SIG as u32,
                cchWText: name.len() as u32 - 1,
                pszWText: PWSTR(name.as_mut_ptr()),
            },
            line,
            look: &look,
        })
        .collect();
    // SAFETY: the menu, the entries, the names and the look all outlive the
    // time it is shown. The window is this thread's.
    unsafe {
        let menu = Menu(CreatePopupMenu().ok()?);
        let words = if plain { MIIM_STRING } else { MIIM_DATA };
        for (index, (line, entry)) in lines.iter().zip(&entries).enumerate() {
            let mut state = if line.does.is_some() { MFS_ENABLED } else { MFS_DISABLED };
            state |= if line.ticked { MFS_CHECKED } else { MFS_ENABLED };
            state |= if line.strong { MFS_DEFAULT } else { MFS_ENABLED };
            let mut kind = if plain { MFT_STRING } else { MFT_OWNERDRAW };
            kind |= if line.is_rule() { MFT_SEPARATOR } else { MFT_STRING };
            let item = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_ID | MIIM_STATE | MIIM_DATA | MIIM_FTYPE | words,
                fType: kind,
                fState: state,
                // Zero is what a menu that was left gives.
                wID: index as u32 + 1,
                dwItemData: std::ptr::from_ref(entry) as usize,
                dwTypeData: if plain { entry.name.pszWText } else { PWSTR::null() },
                cch: entry.name.cchWText,
                ..Default::default()
            };
            InsertMenuItemW(menu.0, index as u32, true, &item).ok()?;
        }
        if !plain {
            let info = MENUINFO {
                cbSize: std::mem::size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND | MIM_STYLE,
                dwStyle: MNS_NOCHECK,
                hbrBack: look.ground,
                ..Default::default()
            };
            let _ = SetMenuInfo(menu.0, &info);
        }
        // Without the first a click elsewhere would not close the menu; the
        // message after it ends the menu's own loop ("TrackPopupMenuEx",
        // remarks).
        let _ = SetForegroundWindow(window);
        let side = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 { TPM_RIGHTALIGN } else { TPM_LEFTALIGN };
        let how = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | side;
        let chosen = TrackPopupMenuEx(menu.0, how.0, at.0, at.1, window, None).0;
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        usize::try_from(chosen).ok()?.checked_sub(1).filter(|index| *index < lines.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Picture;
    use crate::tray::Does;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, GdiFlush, BITMAPINFO, BITMAPINFOHEADER,
        DIB_RGB_COLORS,
    };

    fn line(text: &str, keys: &str, ticked: bool) -> Line {
        let does = Some(Does::Exit);
        Line { text: text.into(), keys: keys.into(), ticked, does, strong: text == "Open GPUTuner" }
    }

    fn lines() -> Vec<Line> {
        vec![
            line("Open GPUTuner", "", false),
            Line::default(),
            line("Quiet", "Ctrl+Shift+1", true),
            line("Everyday", "Ctrl+Shift+2", false),
            line("Full power & more", "", false),
            line("Not tuned", "Ctrl+Shift+0", false),
            Line::default(),
            line("Overlay in games", "", true),
            Line::default(),
            line("Exit", "", false),
        ]
    }

    /// The menu's lines as Windows has them drawn, in a picture: nothing is
    /// shown. The one at `chosen` is under the pointer.
    fn picture(look: &Look, lines: &[Line], chosen: usize) -> Picture {
        let sizes: Vec<_> = lines.iter().map(|line| look.size(line)).collect();
        let width = sizes.iter().map(|size| size.0).max().unwrap();
        let height: i32 = sizes.iter().map(|size| size.1).sum();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: everything is made and released here; the bitmap has the
        // rows `info` describes, and they are read before it goes.
        let mut pixels = unsafe {
            let to = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let before = SelectObject(to, bitmap.into());
            let mut top = 0;
            for (index, (line, size)) in lines.iter().zip(&sizes).enumerate() {
                let at = RECT { left: 0, top, right: width, bottom: top + size.1 };
                look.draw(line, to, at, index == chosen);
                top += size.1;
            }
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize);
            let pixels = pixels.to_vec();
            SelectObject(to, before);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(to);
            pixels
        };
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Picture { width: width as u32, height: height as u32, pixels }
    }

    fn at(picture: &Picture, x: u32, y: u32) -> COLORREF {
        let from = ((y * picture.width + x) * 4) as usize;
        let [blue, green, red] = [0, 1, 2].map(|byte| u32::from(picture.pixels[from + byte]));
        colour(red << 16 | green << 8 | blue)
    }

    #[test]
    fn the_lines_are_drawn_in_the_colours_of_the_taskbar() {
        for (name, colours, dpi) in
            [("dark", &DARK, 96), ("light", &LIGHT, 96), ("dark-150", &DARK, 144)]
        {
            let look = Look::new(dpi, colours);
            let picture = picture(&look, &lines(), 3);
            crate::draw::tests::show(&format!("menu-{name}"), &picture);
            let y = |design: i32| look.px(design) as u32;
            assert_eq!(picture.height, 7 * y(HEIGHT) + 3 * y(RULE));
            assert_eq!(at(&picture, 1, 1), colours.ground);
            // The line under the pointer, and the thin line between parts.
            assert_eq!(at(&picture, y(LEFT) / 4, y(HEIGHT) * 2 + y(RULE) + y(HEIGHT) / 2), colours.chosen);
            assert_eq!(at(&picture, 1, y(HEIGHT) + y(RULE) / 2), colours.rule);
            // A tick stands before "Quiet" and none before "Not tuned".
            let ticked = |top: u32| {
                let marks = |x| (top..top + y(HEIGHT)).any(|y| at(&picture, x, y) != colours.ground);
                (0..y(LEFT)).any(marks)
            };
            assert!(ticked(y(HEIGHT) + y(RULE)));
            assert!(!ticked(y(HEIGHT) * 4 + y(RULE)));
        }
    }

    #[test]
    fn a_line_has_room_for_its_words_and_its_keys() {
        let look = Look::new(96, &DARK);
        let (short, _) = look.size(&line("Quiet", "", false));
        assert_eq!(short, LEAST);
        let (named, height) = look.size(&line("A profile with a name of some length", "", false));
        let (both, _) = look.size(&line("A profile with a name of some length", "Ctrl+Shift+1", false));
        assert!(named > LEAST && both > named + BETWEEN && height == HEIGHT);
    }
}
