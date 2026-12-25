use super::*;
use crate::overlay::tests::screen;
use crate::settings::ProfileKeys;
use crate::switch::tests::{gpu, profile, Fake};
use gt_core::ProfileState;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetSystemMetrics, PostMessageW, SM_CXSCREEN, SM_CYSCREEN, WM_CANCELMODE,
    WM_CONTEXTMENU, WM_HOTKEY,
};

fn keys(profile: &str, keys: &str) -> ProfileKeys {
    ProfileKeys { profile: profile.into(), keys: keys.into() }
}

#[test]
fn shortcuts_are_taken_as_the_file_has_them_and_only_for_who_may_use_them() {
    let mut tray = TraySettings {
        enabled: true,
        shortcuts: vec![keys("a", "Ctrl+Shift+1"), keys("b", "Win+L"), keys("c", "F13")],
        not_tuned: Some("Ctrl+Shift+0".into()),
    };
    let found = wanted(&tray, true);
    let of = |id: &str| Wish::Profile(id.into(), None);
    let wishes: Vec<_> = found.iter().map(|(text, _, wish)| (text.as_str(), wish.clone())).collect();
    let expected = [("Ctrl+Shift+1", of("a")), ("F13", of("c")), ("Ctrl+Shift+0", Wish::NotTuned(None))];
    assert_eq!(wishes, expected);
    assert!(wanted(&tray, false).is_empty());
    tray.enabled = false;
    assert!(wanted(&tray, true).is_empty());
}

#[test]
fn what_was_refused_is_told_with_its_reason_and_what_went_well_is_not() {
    let mut outcome = Outcome { by_keys: true, name: Some("Quiet".into()), refused: None };
    assert_eq!(refusal(&outcome), None);
    outcome.refused = Some("A stability test is running.".into());
    let told = refusal(&outcome).unwrap();
    assert_eq!(told.title, "Quiet was not applied");
    assert_eq!(told.text, "A stability test is running.");
    outcome.name = None;
    assert_eq!(refusal(&outcome).unwrap().title, "The tune was not put back");
}

/// The program with a service of the test's own, for some seconds.
struct Shown {
    program: Program,
    began: Instant,
}

impl Handler for Shown {
    fn begin(&mut self, home: &Home) {
        self.program.begin(home);
    }
    fn look(&mut self, home: &Home) -> Option<u32> {
        let next = self.program.look(home);
        next.filter(|_| self.began.elapsed() < Duration::from_secs(9))
    }
    fn keys(&mut self, home: &Home, number: i32) {
        self.program.keys(home, number);
    }
    fn menu(&mut self, home: &Home) -> Vec<Line> {
        self.program.menu(home)
    }
    fn chosen(&mut self, home: &Home, does: Does) -> bool {
        self.program.chosen(home, does)
    }
    fn news(&mut self, home: &Home) {
        self.program.news(home);
    }
}

/// Shows the icon, its menu, the note after a shortcut that was refused and
/// its notification, and writes pictures of the screen. Run by hand, on a
/// desktop that is not locked.
#[test]
#[ignore = "shows an icon, a menu and a notification"]
fn the_icon_the_menu_and_the_note_are_seen() {
    crate::see_every_pixel();
    let folder = std::env::temp_dir().join(format!("gt-overlay-tray-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut files = Files::new(folder.clone(), true);
    let seen = Seen {
        connected: true,
        gpus: vec![gpu("a", "One", 1, Some("p-1"))],
        profiles: vec![
            profile("p-1", "Quiet", 1, ProfileState::Kept),
            profile("p-2", "Everyday", 1, ProfileState::Kept),
            profile("p-3", "Full power", 1, ProfileState::Kept),
        ],
    };
    let tray = TraySettings {
        enabled: true,
        shortcuts: vec![keys("p-1", "Ctrl+Alt+Shift+F5"), keys("p-2", "Ctrl+Alt+Shift+F6")],
        not_tuned: Some("Ctrl+Alt+Shift+F7".into()),
    };
    // SAFETY: plain questions about the desktop.
    let (wide, high) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let fake = Fake::new(seen);
    let theirs = fake.clone();
    let user = std::thread::spawn(move || {
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        let picture = |name: &str, at: (i32, i32), size: (u32, u32)| {
            crate::draw::tests::show(name, &screen(at, size.0, size.1));
        };
        wait(1_500);
        // SAFETY: messages to the test's own window.
        let post = |message, w: usize, l: isize| unsafe {
            let home = FindWindowW(windows::core::w!("GPUTuner2.Background"), None).unwrap();
            PostMessageW(Some(home), message, WPARAM(w), LPARAM(l)).unwrap();
        };
        let at = (wide - 700, high - 120);
        post(FROM_ICON, (at.1 as usize) << 16 | at.0 as usize, WM_CONTEXTMENU as isize);
        wait(900);
        picture("tray-menu", (at.0 - 40, at.1 - 520), (740, 640));
        post(WM_CANCELMODE, 0, 0);
        wait(400);
        post(WM_HOTKEY, KEYS as usize + 2, 0);
        wait(500);
        picture("tray-note", (wide / 2 - 300, high - 300), (600, 300));
        wait(1_500);
        theirs.refuse("This is a test of the notification.");
        post(WM_HOTKEY, KEYS as usize + 1, 0);
        wait(1_500);
        picture("tray-refused", (wide / 2 - 300, high - 300), (600, 300));
        picture("tray-notice", (wide - 900, high - 500), (900, 500));
    });
    crate::window::run(|home| {
        let window = |title| crate::window::Window::new(title);
        let worker = crate::worker::Worker::start(|| None::<Fake>);
        let shown = window(windows::core::w!("GPUTuner overlay"))?;
        let overlay = Overlay::new(files.changed().unwrap_or_default(), files.state(), shown, worker);
        let changes = fake.clone();
        let change = move || Some(changes.to_change());
        let switcher = Switcher::start(move || Some(fake.clone()), change, home.teller());
        let note = Note::new(window(windows::core::w!("GPUTuner"))?);
        let parts = Parts { files, overlay, tray, switcher, note, own: None, may_tune: true };
        Ok(Box::new(Shown { program: Program::new(parts), began: Instant::now() }))
    })
    .unwrap();
    user.join().unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}
