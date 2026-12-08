//! Opening a program as the signed-in person: the setup runs with
//! administrator rights, which the window must not inherit, so the setup
//! does not start it. It asks the desktop's own shell (Explorer, which runs
//! as the person who is signed in) to open it, through the shell's COM
//! objects, step by step:
//!
//! 1. the shell windows object (`CoCreateInstance` of `CLSID_ShellWindows`,
//!    served by the running Explorer);
//! 2. its desktop window (`IShellWindows::FindWindowSW` with the location
//!    `CSIDL_DESKTOP`, the class `SWC_DESKTOP` and `SWFO_NEEDDISPATCH`, so
//!    that the window's dispatch object comes back);
//! 3. the desktop's browser (`IServiceProvider::QueryService` for the
//!    service `SID_STopLevelBrowser`, as `IShellBrowser`);
//! 4. its active view (`IShellBrowser::QueryActiveShellView`);
//! 5. the view's background object (`IShellView::GetItemObject` with
//!    `SVGIO_BACKGROUND`, as `IDispatch`), which is the folder view's
//!    automation object, `IShellFolderViewDual`;
//! 6. that object's application (`IShellFolderViewDual::Application`), the
//!    shell's own `Shell` object, as `IShellDispatch2`;
//! 7. `IShellDispatch2::ShellExecute` with the file, its arguments, its
//!    folder, the operation "open" and how to show it. The program then
//!    runs as a child of Explorer, with Explorer's rights.
//!
//! Any step that fails ends it with the step's name and code; nothing is
//! started any other way. COM is initialised on the calling thread for the
//! call (single-threaded apartment) and released again by a guard, after
//! every interface taken has been released.
//!
//! *COM's security, set before the first call that reaches the shell.* The
//! setup runs elevated and calls objects that the unelevated desktop serves,
//! so it does not run on COM's default security for the process. Right
//! after COM is initialised, once per process, `CoInitializeSecurity` is
//! called with no security descriptor, `cAuthSvc` -1, the authentication
//! level `RPC_C_AUTHN_LEVEL_DEFAULT`, the impersonation level
//! `RPC_C_IMP_LEVEL_IDENTIFY` (a server may learn who the setup is, never
//! act as it), and the capabilities `EOAC_NO_CUSTOM_MARSHAL` (only classes
//! Windows itself implements are unmarshaled) and `EOAC_DISABLE_AAA` (no
//! activation may start a server under the setup's identity). A process can
//! set its security once: `RPC_E_TOO_LATE` counts as done only when this
//! module set it earlier in the process (a flag kept for the whole
//! process); on the first call, or with any other failure, the launch
//! fails and nothing is asked of the shell ([`judge_security`]).
//!
//! - `CoInitializeSecurity`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-coinitializesecurity>
//! - `EOLE_AUTHENTICATION_CAPABILITIES`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/objidl/ne-objidl-eole_authentication_capabilities>
//!
//! References (Microsoft Learn):
//! - `CoInitializeEx` (S_OK and S_FALSE each need a `CoUninitialize`;
//!   `RPC_E_CHANGED_MODE` means the thread already has another apartment,
//!   which is then left alone), `CoUninitialize`, `CoCreateInstance`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-coinitializeex>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-couninitialize>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-cocreateinstance>
//! - `IShellWindows::FindWindowSW`; `ShellWindowTypeConstants`,
//!   `ShellWindowFindWindowOptions`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/exdisp/nf-exdisp-ishellwindows-findwindowsw>
//! - `IServiceProvider::QueryService`; `SID_STopLevelBrowser`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/servprov/nf-servprov-iserviceprovider-queryservice(refguid_refiid_void)>
//! - `IShellBrowser::QueryActiveShellView`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellbrowser-queryactiveshellview>
//! - `IShellView::GetItemObject`, `SVGIO_BACKGROUND`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellview-getitemobject>
//! - `ShellFolderView.Application` (`IShellFolderViewDual`).
//!   <https://learn.microsoft.com/en-us/windows/win32/shell/shellfolderview-application>
//! - `Shell.ShellExecute` (`IShellDispatch2`): file, arguments, folder,
//!   operation, and the window's show value (0 hidden, 1 normal).
//!   <https://learn.microsoft.com/en-us/windows/win32/shell/shell-shellexecute>

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

use windows::core::{Interface, BSTR, HRESULT};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, RPC_E_TOO_LATE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoUninitialize, IDispatch,
    IServiceProvider, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    EOAC_DISABLE_AAA, EOAC_NO_CUSTOM_MARSHAL, EOLE_AUTHENTICATION_CAPABILITIES,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IDENTIFY,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellView, IShellWindows,
    ShellWindows, CSIDL_DESKTOP, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP,
    SWFO_NEEDDISPATCH,
};

/// The show value of a normal window (`SW_SHOWNORMAL`).
pub const SHOW_NORMAL: i32 = 1;

/// The show value of a hidden window (`SW_HIDE`).
pub const SHOW_HIDDEN: i32 = 0;

/// COM on this thread for as long as it lives.
struct Apartment {
    /// Whether this guard initialised COM and so must release it.
    initialised: bool,
}

impl Apartment {
    /// Initialises COM on this thread as a single-threaded apartment. A
    /// thread that already has a multithreaded one keeps it.
    fn enter() -> Result<Self, String> {
        // SAFETY: no reserved pointer; documented flags.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if result.is_ok() {
            // S_OK, or S_FALSE when it was initialised already: both are
            // matched by one CoUninitialize.
            Ok(Self { initialised: true })
        } else if result == RPC_E_CHANGED_MODE {
            Ok(Self { initialised: false })
        } else {
            Err(format!("CoInitializeEx failed with code {:#010x}", result.0))
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.initialised {
            // SAFETY: matches the successful CoInitializeEx of `enter` on
            // this thread; every interface was released before.
            unsafe { CoUninitialize() };
        }
    }
}

/// Whether this module has set the process's COM security; held while it
/// is set, so that two threads never race on it.
static SECURITY_SET_BY_US: Mutex<bool> = Mutex::new(false);

/// Judges what `CoInitializeSecurity` gave (`result`), knowing whether this
/// module had set the security earlier in the process (`set_before`): `Ok`
/// when the security is ours, an error that fails the launch otherwise.
/// Pure.
pub fn judge_security(result: Result<(), HRESULT>, set_before: bool) -> Result<(), String> {
    match result {
        Ok(()) => Ok(()),
        Err(code) if code == RPC_E_TOO_LATE && set_before => Ok(()),
        Err(code) if code == RPC_E_TOO_LATE => Err(
            "CoInitializeSecurity failed with RPC_E_TOO_LATE: COM's security for this process was \
             set before, not by the setup, so the shell was not asked"
                .to_owned(),
        ),
        Err(code) => Err(format!(
            "CoInitializeSecurity failed with code {:#010x}, so the shell was not asked",
            code.0
        )),
    }
}

/// Sets the process's COM security as the module's description says, or
/// confirms that this module set it before.
fn set_security() -> Result<(), String> {
    let mut set = SECURITY_SET_BY_US.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let capabilities =
        EOLE_AUTHENTICATION_CAPABILITIES(EOAC_NO_CUSTOM_MARSHAL.0 | EOAC_DISABLE_AAA.0);
    // SAFETY: no security descriptor, no authentication services list and
    // no authentication list (all optional and null), -1 services as the
    // page requires with a null descriptor, documented level and flag
    // values; COM is initialised on this thread.
    let result = unsafe {
        CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IDENTIFY,
            None,
            capabilities,
            None,
        )
    }
    .map_err(|e| e.code());
    judge_security(result, *set)?;
    *set = true;
    Ok(())
}

/// What a failed step says: its name and code, or that it gave nothing.
fn failed(step: &str, error: &windows::core::Error) -> String {
    if error.code().is_ok() {
        format!("{step} gave nothing")
    } else {
        format!("{step} failed with code {:#010x}", error.code().0)
    }
}

/// `path` as a BSTR, its UTF-16 as Windows has it.
fn bstr(path: &Path) -> BSTR {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    BSTR::from_wide(&wide)
}

/// Asks the desktop's shell to open `file` with `arguments` in the folder
/// `directory`, its window shown as `show` ([`SHOW_NORMAL`],
/// [`SHOW_HIDDEN`]). Returns once the shell has taken the request; the
/// program runs as a child of the shell. Starts nothing itself.
pub fn shell_execute(file: &Path, arguments: &str, directory: &Path, show: i32) -> Result<(), String> {
    let _apartment = Apartment::enter()?;
    // Before the first call that reaches the shell.
    set_security()?;
    // Every interface is taken and released inside this call, before the
    // guard leaves the apartment.
    ask_the_shell(file, arguments, directory, show)
}

/// The seven steps of the module's description.
fn ask_the_shell(file: &Path, arguments: &str, directory: &Path, show: i32) -> Result<(), String> {
    // SAFETY (for every call below): each is a documented COM call on an
    // interface held for the whole call, with arguments that outlive it.
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
        .map_err(|e| failed("CoCreateInstance(CLSID_ShellWindows)", &e))?;
    let location = VARIANT::from(CSIDL_DESKTOP as i32);
    let root = VARIANT::default();
    let mut window = 0i32;
    let desktop: IDispatch = unsafe {
        windows.FindWindowSW(&location, &root, SWC_DESKTOP, &mut window, SWFO_NEEDDISPATCH)
    }
    .map_err(|e| failed("IShellWindows::FindWindowSW (no desktop shell is running?)", &e))?;
    let provider: IServiceProvider =
        desktop.cast().map_err(|e| failed("The desktop's IServiceProvider", &e))?;
    let browser: IShellBrowser = unsafe { provider.QueryService(&SID_STopLevelBrowser) }
        .map_err(|e| failed("IServiceProvider::QueryService(SID_STopLevelBrowser)", &e))?;
    let view: IShellView = unsafe { browser.QueryActiveShellView() }
        .map_err(|e| failed("IShellBrowser::QueryActiveShellView", &e))?;
    let background: IDispatch = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }
        .map_err(|e| failed("IShellView::GetItemObject(SVGIO_BACKGROUND)", &e))?;
    let folder_view: IShellFolderViewDual =
        background.cast().map_err(|e| failed("The view's IShellFolderViewDual", &e))?;
    let application: IDispatch = unsafe { folder_view.Application() }
        .map_err(|e| failed("IShellFolderViewDual::Application", &e))?;
    let shell: IShellDispatch2 =
        application.cast().map_err(|e| failed("The shell's IShellDispatch2", &e))?;
    let arguments = VARIANT::from(BSTR::from(arguments));
    let directory = VARIANT::from(bstr(directory));
    let operation = VARIANT::from(BSTR::from("open"));
    let show = VARIANT::from(show);
    unsafe { shell.ShellExecute(&bstr(file), &arguments, &directory, &operation, &show) }
        .map_err(|e| failed("IShellDispatch2::ShellExecute", &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Starts `cmd.exe /d /c exit`, hidden, through the desktop's shell:
    /// the whole way the setup's "Open GPUTuner" goes, COM's security
    /// (`CoInitializeSecurity` with the module's flags) included, so that it
    /// shows whether the shell's objects still marshal under those flags.
    /// The test harness sets no COM security of its own. It starts a program,
    /// so no builder runs it; the lead does, signed in at the desktop.
    #[test]
    #[ignore = "starts a program through the desktop's shell; the lead runs it"]
    fn real_shell_launch_starts_a_hidden_command_through_the_desktop() {
        let windows = crate::real::windows_directory().unwrap();
        let folder = Path::new(&windows);
        let cmd = folder.join("System32").join("cmd.exe");
        shell_execute(&cmd, "/d /c exit", folder, SHOW_HIDDEN).unwrap();
    }

    #[test]
    fn too_late_counts_as_set_only_when_this_module_set_it_before() {
        assert_eq!(judge_security(Ok(()), false), Ok(()));
        assert_eq!(judge_security(Err(RPC_E_TOO_LATE), true), Ok(()));
        let first = judge_security(Err(RPC_E_TOO_LATE), false).unwrap_err();
        assert!(first.contains("RPC_E_TOO_LATE") && first.contains("not asked"), "{first}");
        let denied = HRESULT(0x8007_0005_u32 as i32);
        for set_before in [false, true] {
            let other = judge_security(Err(denied), set_before).unwrap_err();
            assert!(other.contains("0x80070005"), "{other}");
        }
    }

    #[test]
    fn a_step_that_gives_nothing_says_so() {
        let empty = windows::core::Error::empty();
        assert_eq!(failed("Step", &empty), "Step gave nothing");
        let denied = windows::core::Error::from_hresult(HRESULT(0x8007_0005_u32 as i32));
        assert_eq!(failed("Step", &denied), "Step failed with code 0x80070005");
    }
}
