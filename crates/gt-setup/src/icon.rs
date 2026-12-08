//! The app's icon on the dialog's title bar. The setup, the remove program
//! and the preview carry it as their icon resource group 1 (the build
//! script writes it). When a task dialog's window is created
//! (`TDN_CREATED`, for every dialog started), the icon is loaded from this
//! program's own module in the small and the large system sizes and given
//! to the window (`WM_SETICON`, `ICON_SMALL` and `ICON_BIG`); when the
//! dialog is destroyed (`TDN_DESTROYED`) the window is given no icon again
//! and the icons are destroyed. A program without that resource (the test
//! harness, `gputuner-pack`), or a load that fails, leaves Windows' icon,
//! silently.
//!
//! Which icons are loaded at which sizes is decided by [`plan`], which a
//! test reaches; the loading and the messages cannot be tested without a
//! window, and the lead looks at them in the preview.
//!
//! References (Microsoft Learn):
//! - `LoadImageW` (`IMAGE_ICON`, `LR_DEFAULTCOLOR`; an icon loaded without
//!   `LR_SHARED` is the caller's to destroy with `DestroyIcon`).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-loadimagew>
//! - `WM_SETICON`.
//!   <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-seticon>
//! - `GetSystemMetrics` (`SM_CXSMICON`, `SM_CYSMICON`, `SM_CXICON`,
//!   `SM_CYICON`), `GetModuleHandleW` with no name: this program's module.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-getmodulehandlew>
//! - Task dialog notifications (`TDN_CREATED`, `TDN_DESTROYED`).
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/bumper-task-dialogs-reference-notifications>

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, LoadImageW, SendMessageW, HICON, ICON_BIG, ICON_SMALL,
    IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
};

/// The id of the app's icon resource group in the programs' resources.
pub const ICON_RESOURCE_ID: u16 = 1;

/// Which of the window's two icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// The title bar's (`ICON_SMALL`).
    Small,
    /// The one Alt+Tab shows (`ICON_BIG`).
    Big,
}

impl Slot {
    /// `WM_SETICON`'s `wParam` for it.
    pub fn wparam(self) -> usize {
        match self {
            Self::Small => ICON_SMALL as usize,
            Self::Big => ICON_BIG as usize,
        }
    }
}

/// The icons to load, with their sizes in pixels, from the system's small
/// and large icon sizes: each slot whose size Windows gave (a size of 0
/// means it gave none, and that slot keeps Windows' icon). Pure.
pub fn plan(small: (i32, i32), large: (i32, i32)) -> Vec<(Slot, i32, i32)> {
    [(Slot::Small, small), (Slot::Big, large)]
        .into_iter()
        .filter(|(_, (width, height))| *width > 0 && *height > 0)
        .map(|(slot, (width, height))| (slot, width, height))
        .collect()
}

/// The icons loaded for one dialog's window; destroyed when dropped.
#[derive(Debug, Default)]
pub struct WindowIcons {
    loaded: Vec<(Slot, HICON)>,
}

impl WindowIcons {
    /// Loads the app's icon from this program's module in the sizes of
    /// [`plan`]. Each one that cannot be loaded is left out, silently.
    pub fn load() -> Self {
        // SAFETY: plain queries with documented index values.
        let (small, large) = unsafe {
            (
                (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)),
                (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON)),
            )
        };
        // SAFETY: no name: the handle of this program's own module, which
        // is not to be freed.
        let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
            return Self::default();
        };
        let mut loaded = Vec::new();
        for (slot, width, height) in plan(small, large) {
            // SAFETY: the module is this program's; the name is the
            // resource id as an integer resource (MAKEINTRESOURCE), as the
            // page allows; documented type and flag values.
            let image = unsafe {
                LoadImageW(
                    Some(HINSTANCE(module.0)),
                    PCWSTR(usize::from(ICON_RESOURCE_ID) as *const u16),
                    IMAGE_ICON,
                    width,
                    height,
                    LR_DEFAULTCOLOR,
                )
            };
            if let Ok(handle) = image {
                loaded.push((slot, HICON(handle.0)));
            }
        }
        Self { loaded }
    }

    /// How many icons were loaded.
    pub fn len(&self) -> usize {
        self.loaded.len()
    }

    /// Whether none was loaded.
    pub fn is_empty(&self) -> bool {
        self.loaded.is_empty()
    }

    /// Gives the window `hwnd` each icon loaded.
    pub fn apply(&self, hwnd: HWND) {
        for (slot, icon) in &self.loaded {
            set_icon(hwnd, *slot, icon.0 as isize);
        }
    }

    /// Takes each icon given back from the window `hwnd` (it gets none),
    /// so that the icons can be destroyed while the window still exists.
    pub fn detach(&self, hwnd: HWND) {
        for (slot, _) in &self.loaded {
            set_icon(hwnd, *slot, 0);
        }
    }
}

impl Drop for WindowIcons {
    fn drop(&mut self) {
        for (_, icon) in self.loaded.drain(..) {
            // SAFETY: loaded by LoadImageW without LR_SHARED, so ours to
            // destroy, once; no window uses it any longer.
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

/// Sends `WM_SETICON` for `slot` with `icon` (0 for none).
fn set_icon(hwnd: HWND, slot: Slot, icon: isize) {
    // SAFETY: `hwnd` is the task dialog's window, given to its callback by
    // Windows; the message and its arguments are as documented.
    let _ = unsafe { SendMessageW(hwnd, WM_SETICON, Some(WPARAM(slot.wparam())), Some(LPARAM(icon))) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sizes_windows_gives_are_loaded_small_first() {
        assert_eq!(plan((16, 16), (32, 32)), vec![(Slot::Small, 16, 16), (Slot::Big, 32, 32)]);
        assert_eq!(plan((20, 20), (40, 40)), vec![(Slot::Small, 20, 20), (Slot::Big, 40, 40)]);
    }

    #[test]
    fn a_size_windows_does_not_give_keeps_windows_icon_for_that_slot() {
        assert_eq!(plan((0, 0), (32, 32)), vec![(Slot::Big, 32, 32)]);
        assert_eq!(plan((16, 0), (32, 32)), vec![(Slot::Big, 32, 32)]);
        assert_eq!(plan((16, 16), (0, 0)), vec![(Slot::Small, 16, 16)]);
        assert!(plan((0, 0), (0, 0)).is_empty());
    }

    #[test]
    fn the_slots_are_wm_seticons_values() {
        assert_eq!(Slot::Small.wparam(), 0);
        assert_eq!(Slot::Big.wparam(), 1);
    }

    #[test]
    fn loading_in_a_program_without_the_resource_or_with_it_never_fails_loudly() {
        // The test harness may or may not carry the build script's
        // resources; either way loading gives at most the two icons, and
        // dropping them destroys what was loaded. No window is involved.
        let icons = WindowIcons::load();
        assert!(icons.len() <= 2);
        drop(icons);
    }
}
