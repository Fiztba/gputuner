//! The setup's one dialog: Windows' task dialog (`TaskDialogIndirect` from
//! `comctl32.dll` version 6, loaded at run time after the library search
//! has been narrowed), which moves through its pages: the question, the
//! page that shows while the setup works, the end.
//!
//! The dialog runs on a thread of its own, so that the setup's steps run on
//! the main thread and wait as they need to; the two meet in a small shared
//! state. The dialog's callback looks at that state on a timer and moves to
//! the page the steps asked for (`TDM_NAVIGATE_PAGE`). Which page is on
//! screen, what a click does, and when the next page may be taken are
//! decided by [`crate::dialog_state`], which is tested on its own: a click
//! is judged against the page Windows has reported as shown, and no new
//! page is taken while a move is under way.
//!
//! - The question: the default button goes ahead; Cancel (also Escape and
//!   the title bar's close button, which Windows reports as Cancel) ends
//!   the dialog.
//! - While the setup works: a moving (marquee) bar. A task dialog always
//!   has a button, so this page has one, Close, disabled for as long as it
//!   shows. The page does not allow cancellation, and every click on it is
//!   refused, so the dialog cannot be closed while install runs. When the
//!   steps are done and have nothing to say, the dialog ends itself from
//!   this page ([`Dialog::finish`]): the button is enabled and clicked
//!   (`TDM_CLICK_BUTTON`). Before that the setup, while it is the program in
//!   front, lets another take its place (`AllowSetForegroundWindow` with
//!   `ASFW_ANY`), so that the app that is opened next comes to the front.
//! - The end: Close ends it; Copy details puts the details on the
//!   clipboard and keeps the dialog open; Open GPUTuner, on the one page
//!   that has it, ends it and tells the steps so ([`Ending::Open`]); the
//!   steps, not the dialog, then ask the shell to open the window. A page
//!   shown after the dialog has ended starts a new dialog.
//!
//! The window's title is the page's ([`Page::window_title`]): the setup's
//! or the remove program's. Its icon is the app's, from this program's own
//! resources, given when the window is created ([`crate::icon`]).
//!
//! When the dialog's library cannot be loaded, or the dialog cannot be
//! made, the same words are shown in plain message boxes (`MessageBoxW`,
//! from `user32.dll`), with nothing shown while the setup works.
//!
//! References (Microsoft Learn):
//! - `TaskDialogIndirect`, `TASKDIALOGCONFIG` (flags, `pButtons`,
//!   `nDefaultButton`, `pszExpandedInformation`, `pszCollapsedControlText`,
//!   `pszExpandedControlText`, `pfCallback`, `lpCallbackData`); with no
//!   button given, the dialog has an OK button.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/commctrl/nf-commctrl-taskdialogindirect>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/commctrl/ns-commctrl-taskdialogconfig>
//! - The callback; for `TDN_BUTTON_CLICKED`, returning `S_FALSE` keeps the
//!   dialog open.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/commctrl/nc-commctrl-pftaskdialogcallback>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdn-button-clicked>
//! - `TDF_CALLBACK_TIMER` and `TDN_TIMER` (about every 200 ms).
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdn-timer>
//! - `TDN_CREATED`, `TDN_NAVIGATED`, `TDN_DESTROYED`.
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdn-created>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdn-navigated>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdn-destroyed>
//! - `TDM_NAVIGATE_PAGE`, `TDM_ENABLE_BUTTON`, `TDM_SET_PROGRESS_BAR_MARQUEE`
//!   (with `TDF_SHOW_MARQUEE_PROGRESS_BAR`), `TDM_CLICK_BUTTON`.
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdm-navigate-page>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdm-enable-button>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdm-set-progress-bar-marquee>
//!   <https://learn.microsoft.com/en-us/windows/win32/controls/tdm-click-button>
//! - `pszMainIcon`: `TD_ERROR_ICON` (a stop-sign icon) on a page that
//!   reports a failure, `TD_WARNING_ICON` (an exclamation-point icon) on a
//!   page that warns; `MB_ICONWARNING` is the message box's same sign.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/commctrl/ns-commctrl-taskdialogconfig>
//! - `TDF_ALLOW_DIALOG_CANCELLATION`: Alt+F4, Escape and the close button
//!   close the dialog even without a Cancel button.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/commctrl/ns-commctrl-taskdialogconfig>
//! - The clipboard: `OpenClipboard`, `EmptyClipboard`, `SetClipboardData`
//!   with `CF_UNICODETEXT` and memory from `GlobalAlloc(GMEM_MOVEABLE)`,
//!   which the clipboard owns once the call succeeds.
//!   <https://learn.microsoft.com/en-us/windows/win32/dataxchg/using-the-clipboard>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setclipboarddata>
//! - `AllowSetForegroundWindow`: it does nothing unless this process may set
//!   the foreground window itself, and lapses with the person's next input.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-allowsetforegroundwindow>
//! - `MessageBoxW`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-messageboxw>

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    GlobalFree, HANDLE, HWND, LPARAM, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Controls::{
    TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOG_BUTTON, TASKDIALOG_FLAGS,
    TASKDIALOG_NOTIFICATIONS, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
    TDF_SHOW_MARQUEE_PROGRESS_BAR, TDM_CLICK_BUTTON, TDM_ENABLE_BUTTON, TDM_NAVIGATE_PAGE,
    TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED, TDN_CREATED, TDN_DESTROYED,
    TDN_NAVIGATED, TDN_TIMER, TD_ERROR_ICON, TD_WARNING_ICON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, MessageBoxW, SendMessageW, ASFW_ANY, IDOK, MB_ICONERROR,
    MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND,
};

use crate::codec::Resolved;
use crate::dialog_state::{Click, DialogState, Exchange, Shape};
use crate::icon::WindowIcons;
use crate::loader::{Library, DIALOG_LIBRARY};
use crate::steps::{Dialog, Ending};
use crate::words::{Page, PageKind, CANCEL, CLOSE, FEWER_DETAILS, MORE_DETAILS, PROCEED};

/// `TaskDialogIndirect`'s signature, as commctrl.h gives it.
type TaskDialogIndirectFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

/// The name of the one function taken from the dialog's library.
const TASK_DIALOG_FUNCTION: &std::ffi::CStr = c"TaskDialogIndirect";

/// How long the preview shows each page.
pub const PREVIEW_PAGE_TIME: Duration = Duration::from_secs(2);

/// The marquee's speed: milliseconds between two of its steps.
const MARQUEE_STEP_MS: isize = 30;

/// `TaskDialogIndirect`, taken from `comctl32.dll` loaded from the system
/// folder (version 6 through the program's manifest). The library stays
/// loaded for the rest of the process.
#[derive(Clone, Copy)]
pub struct DialogFunction(TaskDialogIndirectFn);

impl DialogFunction {
    /// Loads the dialog's library and takes the function. The library
    /// search must have been narrowed first.
    pub fn load() -> Result<Self, String> {
        let library = Library::load_from_system(DIALOG_LIBRARY)?;
        let address = library.symbol(TASK_DIALOG_FUNCTION).ok_or_else(|| {
            format!(
                "{DIALOG_LIBRARY} has no TaskDialogIndirect (it is not version 6: {})",
                library.path().map_or_else(|e| e, |path| path.display().to_string())
            )
        })?;
        // The library is never freed: the function stays valid.
        std::mem::forget(library);
        // SAFETY: the address is the export TaskDialogIndirect of
        // comctl32.dll, whose signature commctrl.h gives as this type.
        Ok(Self(unsafe { std::mem::transmute::<_, TaskDialogIndirectFn>(address) }))
    }
}

/// Loads the dialog's library and reports where it came from and whether
/// `TaskDialogIndirect` is in it. For the preview's check.
pub fn resolve_dialog() -> Result<Resolved, String> {
    let library = Library::load_from_system(DIALOG_LIBRARY)?;
    let found = library.symbol(TASK_DIALOG_FUNCTION).is_some();
    Ok(Resolved {
        path: library.path(),
        functions: vec![(TASK_DIALOG_FUNCTION.to_string_lossy().into_owned(), found)],
    })
}

/// What the steps and the dialog's thread share: [`Exchange`], tested in
/// [`crate::dialog_state`].
type Shared = Exchange<Page>;

type SharedState = Arc<(Mutex<Shared>, Condvar)>;

fn lock(shared: &SharedState) -> MutexGuard<'_, Shared> {
    shared.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The real dialog, for the steps.
pub struct TaskDialogUi {
    function: Option<DialogFunction>,
    shared: SharedState,
    thread: Option<JoinHandle<()>>,
}

impl TaskDialogUi {
    /// A dialog drawn with `function`, or, without it, with message boxes.
    pub fn new(function: Option<DialogFunction>) -> Self {
        Self { function, shared: SharedState::default(), thread: None }
    }

    /// Shows `page`: starts the dialog with it, or asks the running dialog
    /// to move to it. `false` when there is no task dialog to show it in.
    fn show(&mut self, page: &Page) -> bool {
        let Some(function) = self.function else {
            return false;
        };
        if lock(&self.shared).error.is_some() {
            return false;
        }
        if self.thread.is_none() {
            // A new dialog: after an end page has closed the last one (the
            // page that says the window could not be opened), nothing of
            // that one may count for this one.
            lock(&self.shared).start_dialog();
            let shared = Arc::clone(&self.shared);
            let first = page.clone();
            self.thread = Some(std::thread::spawn(move || {
                run_dialog(function, first, &shared, None);
            }));
        } else {
            lock(&self.shared).requests.push_back(page.clone());
        }
        true
    }

    /// Waits until `done` holds for the shared state.
    fn wait_for(&self, done: impl Fn(&Shared) -> bool) {
        let mut state = lock(&self.shared);
        while !done(&state) {
            state = self.shared.1.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Whether the dialog failed to be made.
    fn failed(&self) -> bool {
        lock(&self.shared).error.is_some()
    }
}

impl Dialog for TaskDialogUi {
    fn ask(&mut self, page: &Page) -> bool {
        if self.show(page) {
            self.wait_for(|state| state.answer.is_some() || state.closed);
            if !self.failed() {
                return lock(&self.shared).answer == Some(true);
            }
        }
        show_message(page)
    }

    fn show_working(&mut self, page: &Page) {
        // Without a task dialog nothing is shown while the setup works.
        let _ = self.show(page);
    }

    fn show_end(&mut self, page: &Page) -> Ending {
        if self.show(page) {
            self.wait_for(|state| state.closed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            if !self.failed() {
                return lock(&self.shared).ending();
            }
        }
        // A message box has OK alone on an end page, so it offers no Open;
        // its words still say that GPUTuner is in the Start menu.
        show_message(page);
        Ending::Closed
    }

    fn finish(&mut self) {
        // Without a task dialog nothing is shown while the setup works.
        let Some(thread) = self.thread.take() else {
            return;
        };
        lock(&self.shared).finish = true;
        self.wait_for(|state| state.closed);
        let _ = thread.join();
    }
}

/// Shows every page of `pages` in one dialog, each for about two seconds,
/// then closes it: the preview. Changes nothing. Returns why the dialog
/// could not be shown, when it could not.
pub fn preview(function: DialogFunction, pages: Vec<Page>) -> Result<(), String> {
    let mut queue: VecDeque<Page> = pages.into();
    let Some(first) = queue.pop_front() else {
        return Ok(());
    };
    let shared = SharedState::default();
    run_dialog(function, first, &shared, Some(queue));
    let error = lock(&shared).error.take();
    error.map_or(Ok(()), Err)
}

/// The same words in a message box: OK and Cancel for the question (OK
/// goes ahead), OK for an end. For when no task dialog can be shown.
pub(crate) fn show_message(page: &Page) -> bool {
    if page.kind == PageKind::Working {
        return false;
    }
    let mut text = page.title.clone();
    if !page.lines.is_empty() {
        text.push_str("\n\n");
        text.push_str(&page.lines.join("\n"));
    }
    if let Some(details) = &page.details {
        text.push_str("\n\n");
        text.push_str(details);
    }
    let style = match (page.kind, page.failure, page.warning) {
        (PageKind::Question, _, true) => MB_OKCANCEL | MB_ICONWARNING,
        (PageKind::Question, _, false) => MB_OKCANCEL | MB_ICONQUESTION,
        (_, true, _) => MB_OK | MB_ICONERROR,
        (_, false, true) => MB_OK | MB_ICONWARNING,
        (_, false, false) => MB_OK | MB_ICONINFORMATION,
    };
    // SAFETY: both strings are NUL-terminated and outlive the call; no
    // owner window.
    let answer = unsafe {
        MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(page.window_title), style | MB_SETFOREGROUND)
    };
    page.kind == PageKind::Question && answer == IDOK
}

/// A page made ready for the task dialog: the configuration and every
/// string and button it points at, kept together so that the pointers stay
/// valid while the page shows (and after, until the dialog ends).
struct Built {
    details: String,
    /// NUL-terminated UTF-16 strings; their heap buffers do not move.
    _strings: Vec<Vec<u16>>,
    _buttons: Vec<TASKDIALOG_BUTTON>,
    config: TASKDIALOGCONFIG,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Builds the configuration for `page`, with `ui` as the callback's data.
fn build(page: &Page, ui: *mut Ui) -> Box<Built> {
    let mut strings: Vec<Vec<u16>> = Vec::new();
    let mut keep = |text: &str| {
        let buffer = wide(text);
        let pointer = PCWSTR(buffer.as_ptr());
        strings.push(buffer);
        pointer
    };
    let window_title = keep(page.window_title);
    let instruction = keep(&page.title);
    let content = if page.lines.is_empty() { PCWSTR::null() } else { keep(&page.lines.join("\n")) };
    let (expanded, more, fewer) = match &page.details {
        Some(details) => (keep(details), keep(MORE_DETAILS), keep(FEWER_DETAILS)),
        None => (PCWSTR::null(), PCWSTR::null(), PCWSTR::null()),
    };
    let buttons: Vec<TASKDIALOG_BUTTON> = page
        .buttons
        .iter()
        .map(|button| TASKDIALOG_BUTTON { nButtonID: button.id, pszButtonText: keep(&button.text) })
        .collect();
    let mut flags = TDF_CALLBACK_TIMER;
    match page.kind {
        PageKind::Working => flags |= TDF_SHOW_MARQUEE_PROGRESS_BAR,
        PageKind::Question | PageKind::End => flags |= TDF_ALLOW_DIALOG_CANCELLATION,
    }
    let icon = if page.failure {
        TASKDIALOGCONFIG_0 { pszMainIcon: TD_ERROR_ICON }
    } else if page.warning {
        TASKDIALOGCONFIG_0 { pszMainIcon: TD_WARNING_ICON }
    } else {
        TASKDIALOGCONFIG_0::default()
    };
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TASKDIALOG_FLAGS(flags.0),
        pszWindowTitle: window_title,
        Anonymous1: icon,
        pszMainInstruction: instruction,
        pszContent: content,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: page.default_button,
        pszExpandedInformation: expanded,
        pszCollapsedControlText: more,
        pszExpandedControlText: fewer,
        pfCallback: Some(callback),
        lpCallbackData: ui as isize,
        ..Default::default()
    };
    Box::new(Built {
        details: page.details.clone().unwrap_or_default(),
        _strings: strings,
        _buttons: buttons,
        config,
    })
}

/// The dialog's thread's own state, which the callback reaches through
/// `lpCallbackData`.
struct Ui {
    shared: SharedState,
    /// Which page is on screen and what a click does ([`DialogState`]).
    state: DialogState,
    /// Every page built so far, by the index [`DialogState`] gives it, kept
    /// until the dialog ends.
    pages: Vec<Box<Built>>,
    /// When the page on screen appeared.
    shown_at: Instant,
    /// For the preview: the pages still to show.
    preview: Option<VecDeque<Page>>,
    /// The app's icons given to the window, from `TDN_CREATED` to
    /// `TDN_DESTROYED` ([`crate::icon`]).
    icons: Option<WindowIcons>,
}

/// Marks the shared state closed and wakes the steps when it is dropped:
/// at the end of [`run_dialog`], and also if its thread panics.
struct ClosedOnDrop(SharedState);

impl Drop for ClosedOnDrop {
    fn drop(&mut self) {
        lock(&self.0).closed = true;
        self.0 .1.notify_all();
    }
}

/// Runs the task dialog on this thread until it ends, starting with
/// `first`; marks the shared state closed at the end.
fn run_dialog(
    function: DialogFunction,
    first: Page,
    shared: &SharedState,
    preview: Option<VecDeque<Page>>,
) {
    let _closed = ClosedOnDrop(Arc::clone(shared));
    let mut ui = Box::new(Ui {
        shared: Arc::clone(shared),
        state: DialogState::new(Shape::of(&first), preview.is_some()),
        pages: Vec::new(),
        shown_at: Instant::now(),
        preview,
        icons: None,
    });
    let ui_pointer: *mut Ui = &mut *ui;
    let built = build(&first, ui_pointer);
    let config: *const TASKDIALOGCONFIG = &built.config;
    // SAFETY: the pointer is to the box's contents, which do not move.
    unsafe { (*ui_pointer).pages.push(built) };
    // SAFETY: `config` and everything it points at live in `ui.pages`
    // until `ui` drops after the call; the callback reaches `ui` only
    // through `lpCallbackData` while the call runs; the three out-pointers
    // may be null.
    let result = unsafe {
        (function.0)(config, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
    };
    if result.is_err() {
        lock(shared).error =
            Some(format!("TaskDialogIndirect failed with code {:#010x}", result.0));
    }
    drop(ui);
}

/// The task dialog's callback: `data` is the `Ui` of [`run_dialog`].
unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    let ui = data as *mut Ui;
    if ui.is_null() {
        return S_OK;
    }
    match msg {
        TDN_CREATED | TDN_NAVIGATED => {
            // SAFETY: `ui` is the live state of run_dialog; the borrow ends
            // before any message is sent.
            let shown = unsafe {
                let ui = &mut *ui;
                ui.shown_at = Instant::now();
                ui.state.on_shown()
            };
            if msg == TDN_CREATED {
                // The window was just created (each dialog once): the
                // app's icon on its title bar, when this program has it.
                let icons = WindowIcons::load();
                icons.apply(hwnd);
                // SAFETY: as above; no message is sent while borrowed.
                unsafe { (*ui).icons = Some(icons) };
            }
            if matches!(shown, Some((_, PageKind::Working))) {
                send(hwnd, TDM_ENABLE_BUTTON.0, CLOSE as usize, 0);
                send(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE.0, 1, MARQUEE_STEP_MS);
            }
            S_OK
        }
        TDN_BUTTON_CLICKED => on_click(ui, hwnd, wparam.0 as i32),
        TDN_TIMER => {
            on_timer(ui, hwnd);
            S_OK
        }
        TDN_DESTROYED => {
            // The icons: taken back from the window, which still exists,
            // then destroyed.
            // SAFETY: as above; the borrow ends before a message is sent.
            if let Some(icons) = unsafe { (*ui).icons.take() } {
                icons.detach(hwnd);
                drop(icons);
            }
            // SAFETY: as above.
            let shared = unsafe { Arc::clone(&(*ui).shared) };
            lock(&shared).closed = true;
            shared.1.notify_all();
            S_OK
        }
        _ => S_OK,
    }
}

/// Sends one task dialog message.
fn send(hwnd: HWND, message: i32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: `hwnd` is the task dialog's window, given to the callback by
    // Windows; the message and its arguments are as documented.
    unsafe { SendMessageW(hwnd, message as u32, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

/// A button was clicked: `S_FALSE` keeps the dialog open, `S_OK` lets the
/// click close it.
fn on_click(ui: *mut Ui, hwnd: HWND, id: i32) -> HRESULT {
    // SAFETY: `ui` is the live state of run_dialog; the borrow ends before
    // a message is sent; the details are copied out.
    let (click, shared, details) = unsafe {
        let ui = &mut *ui;
        let click = ui.state.on_click(id);
        let details = ui
            .state
            .shown()
            .and_then(|index| ui.pages.get(index))
            .map(|built| built.details.clone())
            .unwrap_or_default();
        (click, Arc::clone(&ui.shared), details)
    };
    let answer = |yes: bool| {
        lock(&shared).answer = Some(yes);
        shared.1.notify_all();
    };
    match click {
        Click::Refuse => S_FALSE,
        Click::Proceed => {
            answer(true);
            send(hwnd, TDM_ENABLE_BUTTON.0, PROCEED as usize, 0);
            send(hwnd, TDM_ENABLE_BUTTON.0, CANCEL as usize, 0);
            S_FALSE
        }
        Click::Cancel => {
            answer(false);
            S_OK
        }
        Click::CopyDetails => {
            let _ = copy_to_clipboard(hwnd, &details);
            S_FALSE
        }
        Click::Open => {
            lock(&shared).open = true;
            S_OK
        }
        Click::Close => S_OK,
    }
}

/// The timer: moves to the page the steps asked for, or, in the preview,
/// to the next page after [`PREVIEW_PAGE_TIME`] and closes after the last.
fn on_timer(ui: *mut Ui, hwnd: HWND) {
    enum Next {
        Nothing,
        Show(Page),
        CloseLast,
        Finish,
    }
    // SAFETY: `ui` is the live state of run_dialog; the borrow ends at the
    // end of this block, before any message is sent (a message can enter
    // the callback again).
    let next = unsafe {
        let ui = &mut *ui;
        // Nothing new while a move is under way: the page on screen is
        // still the old one until TDN_NAVIGATED.
        if !ui.state.may_move() {
            Next::Nothing
        } else if let Some(queue) = ui.preview.as_mut() {
            if ui.shown_at.elapsed() < PREVIEW_PAGE_TIME {
                Next::Nothing
            } else if queue.is_empty() {
                ui.shown_at = Instant::now();
                Next::CloseLast
            } else {
                ui.state.take_next(queue, Shape::of).map_or(Next::Nothing, |(_, page)| Next::Show(page))
            }
        } else {
            let mut shared = lock(&ui.shared);
            let taken = ui.state.take_next(&mut shared.requests, Shape::of);
            let finish = shared.finish;
            drop(shared);
            match taken {
                Some((_, page)) => Next::Show(page),
                None if finish && ui.state.finish() => Next::Finish,
                None => Next::Nothing,
            }
        }
    };
    let page = match next {
        Next::Nothing => return,
        Next::CloseLast => {
            // The last page closes itself; the click is not refused in the
            // preview.
            send(hwnd, TDM_CLICK_BUTTON.0, CLOSE as usize, 0);
            return;
        }
        Next::Finish => {
            // SAFETY: a plain call; without the right to do it, it fails
            // and changes nothing.
            let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            send(hwnd, TDM_ENABLE_BUTTON.0, CLOSE as usize, 1);
            send(hwnd, TDM_CLICK_BUTTON.0, CLOSE as usize, 0);
            return;
        }
        Next::Show(page) => page,
    };
    let built = build(&page, ui);
    let config: *const TASKDIALOGCONFIG = &built.config;
    // SAFETY: as above; the box's contents do not move when it is pushed.
    unsafe { (*ui).pages.push(built) };
    send(hwnd, TDM_NAVIGATE_PAGE.0, 0, config as isize);
}

/// Puts `text` on the clipboard as Unicode text.
fn copy_to_clipboard(hwnd: HWND, text: &str) -> Result<(), String> {
    let units: Vec<u16> = wide(text);
    let bytes = units.len() * size_of::<u16>();
    // SAFETY: the window is the dialog's; the clipboard is closed again
    // below on every path once it has been opened.
    unsafe { OpenClipboard(Some(hwnd)) }.map_err(|e| format!("OpenClipboard: {e}"))?;
    let result = (|| {
        // SAFETY: the clipboard is open and owned by this window.
        unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard: {e}"))?;
        // SAFETY: a plain allocation of `bytes` bytes.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
            .map_err(|e| format!("GlobalAlloc: {e}"))?;
        // SAFETY: `memory` is a live movable allocation of `bytes` bytes;
        // the pointer is used only between lock and unlock.
        let target = unsafe { GlobalLock(memory) };
        if target.is_null() {
            // SAFETY: the allocation is ours and freed once.
            let _ = unsafe { GlobalFree(Some(memory)) };
            return Err("GlobalLock failed".to_owned());
        }
        // SAFETY: `target` is writable for `bytes` bytes and does not
        // overlap `units`.
        unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), target.cast::<u16>(), units.len()) };
        // SAFETY: unlocks the lock taken above.
        let _ = unsafe { GlobalUnlock(memory) };
        // SAFETY: the clipboard is open; on success it owns the memory.
        if let Err(e) = unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))) } {
            // SAFETY: the clipboard did not take it; it is ours to free.
            let _ = unsafe { GlobalFree(Some(memory)) };
            return Err(format!("SetClipboardData: {e}"));
        }
        Ok(())
    })();
    // SAFETY: closes the clipboard opened above.
    let _ = unsafe { CloseClipboard() };
    result
}
