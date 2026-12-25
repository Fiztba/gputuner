//! The files of this program, all in the user's own folder
//! (`%LocalAppData%\GPUTuner2`):
//!
//! - `overlay.json` and `tray.json`, the user's choices. The window writes
//!   them and they are read once a second, so that a choice shows at once
//!   and nothing has to be sent from one program to the other. The one
//!   choice made here is the overlay's switch, in the icon's menu.
//! - `overlay-state.json` and `tray-state.json`, what this program has to
//!   remember and to say: the programs the overlay was shown or hidden over
//!   by hand and what keeps it from being seen; the shortcuts another
//!   program holds and the incidents that were told. It writes them, the
//!   window reads them.
//!
//! None is trusted: at most 64 KiB are read, and nothing that is a link
//! or a junction is opened.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gt_core::{GpuId, IncidentKind};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::view::Layout;

/// The user's choices.
pub const SETTINGS_FILE: &str = "overlay.json";
/// What the overlay remembers.
pub const STATE_FILE: &str = "overlay-state.json";
/// The user's choices for the icon and the profiles' shortcuts.
pub const TRAY_FILE: &str = "tray.json";
/// What the icon remembers.
pub const TRAY_STATE_FILE: &str = "tray-state.json";

/// The largest file that is read, as in the window.
const MAX_BYTES: u64 = 64 * 1024;
/// More programs than anybody switches by hand; the oldest go first.
const MOST_PROGRAMS: usize = 200;

/// `FILE_FLAG_OPEN_REPARSE_POINT`: a link is opened as itself.
const NOT_THROUGH_LINKS: u32 = 0x0020_0000;
/// `FILE_ATTRIBUTE_REPARSE_POINT`.
const IS_LINK: u32 = 0x0400;

/// Which corner of the picture the overlay stands in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    /// Top left.
    #[default]
    TopLeft,
    /// Top right.
    TopRight,
    /// Bottom left.
    BottomLeft,
    /// Bottom right.
    BottomRight,
}

/// How large it is, beside the height of the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    /// Small.
    Small,
    /// As in the design.
    #[default]
    Medium,
    /// Large.
    Large,
}

impl Size {
    /// How much larger than in the design.
    pub fn factor(self) -> f32 {
        match self {
            Size::Small => 0.85,
            Size::Medium => 1.0,
            Size::Large => 1.35,
        }
    }
}

/// The keys that show and hide it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shortcut {
    /// Ctrl+Shift+F9.
    CtrlShiftF9,
    /// Ctrl+Shift+F10.
    #[default]
    CtrlShiftF10,
    /// Ctrl+Shift+F11.
    CtrlShiftF11,
    /// Ctrl+Shift+Insert.
    CtrlShiftInsert,
    /// None.
    None,
}

impl Shortcut {
    /// The virtual key pressed with Ctrl and Shift.
    pub fn key(self) -> Option<u32> {
        match self {
            Shortcut::CtrlShiftF9 => Some(0x78),
            Shortcut::CtrlShiftF10 => Some(0x79),
            Shortcut::CtrlShiftF11 => Some(0x7a),
            Shortcut::CtrlShiftInsert => Some(0x2d),
            Shortcut::None => None,
        }
    }
}

/// `overlay.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Whether the overlay runs at all.
    pub enabled: bool,
    /// What it shows.
    pub layout: Layout,
    /// Where.
    pub corner: Corner,
    /// How large.
    pub size: Size,
    /// The keys.
    pub shortcut: Shortcut,
}

/// A program the user switched the overlay for by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switched {
    /// The program's file, with its path, in lower case.
    pub program: String,
    /// Whether the overlay is shown over it.
    pub shown: bool,
}

/// `overlay-state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The programs switched by hand, the newest last.
    pub programs: Vec<Switched>,
    /// Another program holds the shortcut.
    pub shortcut_taken: bool,
    /// The game that last had a screen to itself, where no overlay is seen;
    /// gone once the overlay has been shown over it.
    pub exclusive: Option<String>,
    /// Why there are no frame times, as the service says it.
    pub no_frames: Option<String>,
}

impl State {
    /// What was chosen by hand for `program`.
    pub fn switched(&self, program: &str) -> Option<bool> {
        self.programs.iter().rev().find(|known| known.program == program).map(|known| known.shown)
    }

    /// Remembers a choice for `program`.
    pub fn switch(&mut self, program: &str, shown: bool) {
        self.programs.retain(|known| known.program != program);
        self.programs.push(Switched { program: program.to_owned(), shown });
        let over = self.programs.len().saturating_sub(MOST_PROGRAMS);
        self.programs.drain(..over);
    }
}

/// The shortcut of one profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileKeys {
    /// The profile's id.
    pub profile: String,
    /// The keys, as [`crate::keys::Keys`] reads them.
    pub keys: String,
}

/// `tray.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TraySettings {
    /// Whether there is an icon, and with it the shortcuts.
    pub enabled: bool,
    /// The profiles that have a shortcut.
    pub shortcuts: Vec<ProfileKeys>,
    /// The shortcut that puts back whatever is applied.
    pub not_tuned: Option<String>,
}

/// An incident that was told, or that was there before the icon was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    /// The GPU.
    pub gpu: GpuId,
    /// When the service noticed it, in seconds since 1970.
    pub at_unix_s: u64,
    /// What it was.
    pub kind: IncidentKind,
}

/// `tray-state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrayState {
    /// The keys another program holds.
    pub taken: Vec<String>,
    /// The newest incident told of each GPU; `None` before the icon was
    /// ever shown, and after it was switched off.
    pub told: Option<Vec<Told>>,
}

/// Whether something is at `path` and is a link, a junction or the like.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.file_attributes() & IS_LINK != 0)
}

/// Opens `name` in `folder` for reading, never through a link.
fn open(folder: &Path, name: &str) -> Option<File> {
    if is_link(folder) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(NOT_THROUGH_LINKS)
        .open(folder.join(name))
        .ok()?;
    let found = file.metadata().ok()?;
    let plain = found.is_file() && found.file_attributes() & IS_LINK == 0;
    (plain && found.len() <= MAX_BYTES).then_some(file)
}

fn read<T: DeserializeOwned>(folder: &Path, name: &str) -> Option<T> {
    let mut text = Vec::new();
    // One byte past the cap, for a file that grows meanwhile.
    open(folder, name)?.take(MAX_BYTES + 1).read_to_end(&mut text).ok()?;
    if text.len() as u64 > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(&text).ok()
}

/// The files, all in one folder.
pub struct Files {
    folder: PathBuf,
    /// When the overlay's choices in use were written.
    written: Option<SystemTime>,
    /// When the icon's were.
    tray_written: Option<SystemTime>,
    /// Whether the state may be written.
    writes: bool,
}

impl Files {
    /// The files in `folder`. With `writes` off nothing is ever written: a
    /// program that has more than the user's ordinary rights must not write
    /// where any program of the user can have put something.
    pub fn new(folder: PathBuf, writes: bool) -> Self {
        Self { folder, written: None, tray_written: None, writes }
    }

    /// Whether anything can be written.
    pub fn writes(&self) -> bool {
        self.writes
    }

    /// The file `name`, when it was written since `last`.
    fn newer<T: DeserializeOwned>(&self, name: &str, last: &mut Option<SystemTime>) -> Option<T> {
        let written = fs::symlink_metadata(self.folder.join(name)).ok()?.modified().ok()?;
        if *last == Some(written) {
            return None;
        }
        let choices = read(&self.folder, name)?;
        *last = Some(written);
        Some(choices)
    }

    /// The user's choices, when they were written since they were last read
    /// here. A file that is missing or cannot be read right now changes
    /// nothing: the window may be replacing it at this moment.
    pub fn changed(&mut self) -> Option<Settings> {
        let mut last = self.written;
        let settings = self.newer(SETTINGS_FILE, &mut last);
        self.written = last;
        settings
    }

    /// The same for the icon's choices.
    pub fn tray_changed(&mut self) -> Option<TraySettings> {
        let mut last = self.tray_written;
        let settings = self.newer(TRAY_FILE, &mut last);
        self.tray_written = last;
        settings
    }

    /// Writes the overlay's choices, for its switch in the icon's menu;
    /// false when they could not be written.
    pub fn choose(&self, settings: &Settings) -> bool {
        self.write(SETTINGS_FILE, settings)
    }

    /// What was remembered; nothing when the file is missing or damaged.
    pub fn state(&self) -> State {
        read(&self.folder, STATE_FILE).unwrap_or_default()
    }

    /// Writes what is to be remembered. A failure costs a memory and is not
    /// said.
    pub fn keep(&self, state: &State) {
        self.write(STATE_FILE, state);
    }

    /// What the icon remembered; nothing when the file is missing or damaged.
    pub fn tray_state(&self) -> TrayState {
        read(&self.folder, TRAY_STATE_FILE).unwrap_or_default()
    }

    /// Writes what the icon is to remember.
    pub fn keep_tray(&self, state: &TrayState) {
        self.write(TRAY_STATE_FILE, state);
    }

    /// Writes `name` through a second file, so that no half of it is ever
    /// read.
    fn write(&self, name: &str, what: &impl Serialize) -> bool {
        let (file, new) = (self.folder.join(name), self.folder.join(format!("{name}.new")));
        if !self.writes || is_link(&self.folder) || is_link(&file) || is_link(&new) {
            return false;
        }
        let Ok(text) = serde_json::to_vec_pretty(what) else { return false };
        fs::write(&new, text).is_ok() && fs::rename(&new, &file).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, removed with it.
    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("gt-overlay-{}-{name}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        fn write(&self, text: &str, second: u64) {
            let path = self.0.join(SETTINGS_FILE);
            fs::write(&path, text).unwrap();
            let file = OpenOptions::new().write(true).open(path).unwrap();
            let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + second);
            file.set_modified(at).unwrap();
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn choices_are_read_once_when_they_change() {
        let folder = Folder::new("choices");
        let mut files = Files::new(folder.0.clone(), true);
        assert_eq!(files.changed(), None, "no file yet");
        folder.write(
            r#"{"enabled": true, "layout": "tuning", "corner": "bottom_right",
                "size": "large", "shortcut": "ctrl_shift_f9"}"#,
            1,
        );
        let chosen = Settings {
            enabled: true,
            layout: Layout::Tuning,
            corner: Corner::BottomRight,
            size: Size::Large,
            shortcut: Shortcut::CtrlShiftF9,
        };
        assert_eq!(files.changed(), Some(chosen));
        assert_eq!(files.changed(), None);
        // What is not named is as at first.
        folder.write(r#"{"enabled": true}"#, 2);
        assert_eq!(files.changed(), Some(Settings { enabled: true, ..Default::default() }));
        // Half a file changes nothing, and is read again when it is whole.
        folder.write(r#"{"enabled": fal"#, 3);
        assert_eq!(files.changed(), None);
        folder.write(r#"{"enabled": false}"#, 4);
        assert_eq!(files.changed(), Some(Settings::default()));
    }

    #[test]
    fn a_large_file_is_not_read() {
        let folder = Folder::new("large");
        let mut files = Files::new(folder.0.clone(), true);
        folder.write(&format!(r#"{{"enabled": true}}{}"#, " ".repeat(64 * 1024)), 1);
        assert_eq!(files.changed(), None);
    }

    #[test]
    fn what_was_switched_by_hand_is_remembered() {
        let folder = Folder::new("state");
        let files = Files::new(folder.0.clone(), true);
        let mut state = files.state();
        assert_eq!(state, State::default());
        state.switch(r"c:\games\one.exe", true);
        state.switch(r"c:\games\film.exe", false);
        state.switch(r"c:\games\one.exe", false);
        state.shortcut_taken = true;
        files.keep(&state);
        let state = files.state();
        assert_eq!(state.programs.len(), 2);
        assert_eq!(state.switched(r"c:\games\one.exe"), Some(false));
        assert_eq!(state.switched(r"c:\games\other.exe"), None);
        assert!(state.shortcut_taken);

        let mut many = State::default();
        for number in 0..250 {
            many.switch(&number.to_string(), true);
        }
        assert_eq!(many.programs.len(), 200);
        assert_eq!((many.switched("49"), many.switched("50")), (None, Some(true)));
    }

    #[test]
    fn a_program_with_more_than_the_users_rights_writes_nothing() {
        let folder = Folder::new("elevated");
        Files::new(folder.0.clone(), false).keep(&State::default());
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);
    }

    #[test]
    fn the_words_of_the_files_are_the_ones_the_window_uses() {
        let settings = serde_json::to_value(Settings::default()).unwrap();
        let expected = serde_json::json!({
            "enabled": false, "layout": "standard", "corner": "top_left",
            "size": "medium", "shortcut": "ctrl_shift_f10",
        });
        assert_eq!(settings, expected);
        let state = serde_json::to_value(State::default()).unwrap();
        let expected = serde_json::json!({
            "programs": [], "shortcut_taken": false, "exclusive": null, "no_frames": null,
        });
        assert_eq!(state, expected);
        let tray = TraySettings {
            enabled: true,
            shortcuts: vec![ProfileKeys { profile: "p-1".into(), keys: "Ctrl+Shift+1".into() }],
            not_tuned: Some("Ctrl+Shift+0".into()),
        };
        let expected = serde_json::json!({
            "enabled": true, "not_tuned": "Ctrl+Shift+0",
            "shortcuts": [{ "profile": "p-1", "keys": "Ctrl+Shift+1" }],
        });
        assert_eq!(serde_json::to_value(tray).unwrap(), expected);
        assert_eq!(serde_json::from_str::<TraySettings>("{}").unwrap(), TraySettings::default());
        let state = TrayState {
            taken: vec!["Ctrl+Shift+1".into()],
            told: Some(vec![Told { gpu: GpuId::new("g0"), at_unix_s: 7, kind: IncidentKind::Dropped }]),
        };
        let expected = serde_json::json!({
            "taken": ["Ctrl+Shift+1"], "told": [{ "gpu": "g0", "at_unix_s": 7, "kind": "dropped" }],
        });
        assert_eq!(serde_json::to_value(state).unwrap(), expected);
    }

    #[test]
    fn the_icons_files_are_apart_from_the_overlays() {
        let folder = Folder::new("tray");
        let mut files = Files::new(folder.0.clone(), true);
        assert_eq!((files.tray_changed(), files.tray_state()), (None, TrayState::default()));
        assert!(files.choose(&Settings { enabled: true, ..Default::default() }));
        fs::write(folder.0.join(TRAY_FILE), r#"{"enabled": true}"#).unwrap();
        assert!(files.changed().unwrap().enabled && files.tray_changed().unwrap().enabled);
        assert_eq!((files.changed(), files.tray_changed()), (None, None));
        files.keep_tray(&TrayState { taken: vec!["F13".into()], told: Some(Vec::new()) });
        assert_eq!(files.tray_state().taken, ["F13"]);
        assert_eq!(files.state(), State::default());
    }
}
