//! The real [`StartMenu`]: the programs folder of the Start menu for all
//! users, as [`gt_platform::dirs::common_start_menu_programs`] gives it
//! (built from `\ProgramData` on the Windows volume, every level judged; no
//! known-folder API, whose answer the environment can move), and a shortcut
//! file written through the shell's own interfaces. Writing **WRITES THE
//! FILE IT IS GIVEN**, which on a real machine is in the Start menu; the
//! tests give it a path under the temp directory only.
//!
//! References (Microsoft Learn):
//! - `CoInitializeEx`: `S_OK` and `S_FALSE` (already initialized on this
//!   thread) each need a matching `CoUninitialize`; `RPC_E_CHANGED_MODE`
//!   means the thread is already in another apartment, which stays usable
//!   and is not uninitialized here.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-coinitializeex>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-couninitialize>
//! - `CoCreateInstance` with `CLSCTX_INPROC_SERVER`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cocreateinstance>
//! - Shell links: a shortcut is made by creating `CLSID_ShellLink`, setting
//!   its path through `IShellLink`, and saving it through its
//!   `IPersistFile`.
//!   <https://learn.microsoft.com/en-us/windows/win32/shell/links>
//! - `IShellLinkW::SetPath`, `SetWorkingDirectory`, `SetDescription`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-setpath>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-setworkingdirectory>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-setdescription>
//! - `IPersistFile::Save`: the absolute path of the file to save to;
//!   `fRemember` TRUE makes it the object's current file.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-ipersistfile-save>
//! - For the tests' read-back: `IPersistFile::Load` with `STGM_READ`,
//!   `IShellLinkW::GetPath` with `SLGP_RAWPATH` (the path as stored, no
//!   environment strings expanded) and `GetWorkingDirectory`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/objidl/nf-objidl-ipersistfile-load>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-getpath>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-getworkingdirectory>

use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use gt_platform::dirs;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

use super::env::{StartMenu, SHORTCUT_NAME};

/// What the shortcut says about itself, where Windows shows a description.
const DESCRIPTION: &str = "GPUTuner";

/// The Start menu of this machine.
pub struct RealStartMenu;

/// A failed call as text: its name and the error Windows gave.
fn failed(call: &str, error: &windows::core::Error) -> String {
    format!("{call} failed with code {:#010x} ({})", error.code().0, error.message())
}

/// COM on this thread for as long as it is held: uninitialized on drop
/// when this call initialized it (`S_OK` or `S_FALSE`).
struct Com {
    initialized: bool,
}

impl Com {
    fn enter() -> Result<Self, String> {
        // SAFETY: no reserved pointer; the flags are documented values.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self { initialized: false });
        }
        result.ok().map_err(|e| failed("CoInitializeEx", &e))?;
        Ok(Self { initialized: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx of `enter` on
            // this same thread; every interface made under it is released
            // before this guard drops (they are declared after it).
            unsafe { CoUninitialize() };
        }
    }
}

/// A new shell link object.
fn new_shell_link() -> Result<IShellLinkW, String> {
    // SAFETY: a documented class id, no outer object, in-process server.
    unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| failed("CoCreateInstance(ShellLink)", &e))
}

impl StartMenu for RealStartMenu {
    /// The shortcut's path in the all-users programs folder, once every
    /// level of that folder has passed its judgment; a level that fails is
    /// the error, naming that level and why. Read-only.
    fn shortcut_path(&self) -> Result<PathBuf, String> {
        dirs::common_start_menu_programs()
            .map(|dir| dir.join(SHORTCUT_NAME))
            .map_err(|e| e.to_string())
    }

    fn write_shortcut(&self, link: &Path, target: &Path, working_dir: &Path) -> Result<(), String> {
        let _com = Com::enter()?;
        let shell_link = new_shell_link()?;
        let (target, working_dir) =
            (HSTRING::from(target.as_os_str()), HSTRING::from(working_dir.as_os_str()));
        // SAFETY: each string is NUL-terminated and outlives the call, which
        // copies it.
        unsafe { shell_link.SetPath(&target) }.map_err(|e| failed("IShellLinkW::SetPath", &e))?;
        // SAFETY: as above.
        unsafe { shell_link.SetWorkingDirectory(&working_dir) }
            .map_err(|e| failed("IShellLinkW::SetWorkingDirectory", &e))?;
        // SAFETY: as above.
        unsafe { shell_link.SetDescription(&HSTRING::from(DESCRIPTION)) }
            .map_err(|e| failed("IShellLinkW::SetDescription", &e))?;
        let file: IPersistFile =
            shell_link.cast().map_err(|e| failed("QueryInterface(IPersistFile)", &e))?;
        // SAFETY: the path is NUL-terminated and outlives the call.
        unsafe { file.Save(&HSTRING::from(link.as_os_str()), true) }
            .map_err(|e| failed("IPersistFile::Save", &e))
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::STGM_READ;
    use windows::Win32::UI::Shell::SLGP_RAWPATH;

    use super::*;

    /// What a shortcut file holds: its target and working folder, read
    /// back through the shell's own interfaces.
    fn read_back(link: &Path) -> (String, String) {
        let _com = Com::enter().unwrap();
        let shell_link = new_shell_link().unwrap();
        let file: IPersistFile = shell_link.cast().unwrap();
        // SAFETY: the path is NUL-terminated and outlives the call.
        unsafe { file.Load(&HSTRING::from(link.as_os_str()), STGM_READ) }.unwrap();
        let mut target = [0u16; 1024];
        let mut working_dir = [0u16; 1024];
        let flags = u32::try_from(SLGP_RAWPATH.0).unwrap();
        // SAFETY: the buffers are writable and their lengths are passed; no
        // find data is asked for.
        unsafe { shell_link.GetPath(&mut target, std::ptr::null_mut(), flags) }.unwrap();
        // SAFETY: as above.
        unsafe { shell_link.GetWorkingDirectory(&mut working_dir) }.unwrap();
        let text = |wide: &[u16]| {
            let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
            String::from_utf16_lossy(&wide[..end])
        };
        (text(&target), text(&working_dir))
    }

    #[test]
    fn a_shortcut_is_written_where_it_is_told_and_reads_back_with_its_target_and_folder() {
        // A folder under the temp directory: never the real Start menu.
        let dir = std::env::temp_dir().join(format!(
            "gt-cli-shell-link-{}-{}",
            std::process::id(),
            gt_platform::secure_dir::random_suffix()
        ));
        std::fs::create_dir(&dir).unwrap();
        let link = dir.join(SHORTCUT_NAME);
        let program_dir = dir.join("Program Files").join("GPUTuner2");
        let window = program_dir.join("gputuner-window.exe");
        RealStartMenu.write_shortcut(&link, &window, &program_dir).unwrap();
        assert_eq!(
            read_back(&link),
            (window.display().to_string(), program_dir.display().to_string())
        );
        // Written anew: a second write replaces the first.
        let other = dir.join("elsewhere");
        let other_window = other.join("gputuner-window.exe");
        RealStartMenu.write_shortcut(&link, &other_window, &other).unwrap();
        assert_eq!(
            read_back(&link),
            (other_window.display().to_string(), other.display().to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_shortcut_goes_into_the_start_menus_programs_folder_for_all_users() {
        // Only the path is worked out; nothing is written there.
        let path = RealStartMenu.shortcut_path().unwrap();
        assert!(path.is_absolute(), "{}", path.display());
        let shown = path.display().to_string();
        assert!(
            shown.ends_with(r"\ProgramData\Microsoft\Windows\Start Menu\Programs\GPUTuner.lnk"),
            "{shown}"
        );
    }
}
