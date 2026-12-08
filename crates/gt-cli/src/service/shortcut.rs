//! Step 9 of install, the Start menu: when a window is installed in the
//! program folder (this build's or an earlier one's), install writes the
//! shortcut `GPUTuner.lnk` into the programs folder of the Start menu for
//! all users, pointing to the installed window by its full path, with the
//! program folder as its working folder, anew on every install. A shortcut
//! that cannot be written is said in one line and does not fail the
//! install. Uninstall removes the shortcut when the entry of that name is a
//! plain file (a link or a folder is left alone, and nothing is followed);
//! a missing one is not mentioned, and a failure is said and does not fail
//! uninstall. `status` says in one line whether it is there.
//!
//! Where the shortcut goes and the writing of the file are behind
//! [`StartMenu`](super::env::StartMenu) (the real one is in `shell_link.rs`);
//! what is here only looks at that path, the entry itself, and removes a
//! plain file.

use std::path::{Path, PathBuf};

use gt_platform::WINDOW_EXE_NAME;

use super::env::Env;
use super::{programs, Progress};

/// What stands at the shortcut's path, the entry itself: a link is not
/// followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// A plain file: the shortcut.
    PlainFile,
    /// Nothing.
    Missing,
    /// Something that is not a plain file: a folder, a junction, a link.
    Other,
    /// It could not be looked at; the text says why.
    Unreadable(String),
}

/// What stands at `path`, the entry itself. Only reads.
pub fn look(path: &Path) -> Found {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Found::PlainFile,
        Ok(_) => Found::Other,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
        Err(e) => Found::Unreadable(e.to_string()),
    }
}

/// The installed window in `program_dir`, when a plain file is there under
/// its name. Only reads.
fn installed_window(program_dir: &Path) -> Option<PathBuf> {
    let window = program_dir.join(WINDOW_EXE_NAME);
    (look(&window) == Found::PlainFile).then_some(window)
}

/// Step 9: writes the shortcut when a window is installed in
/// `program_dir`, and says in one line what was done. Nothing here fails
/// the install. Without a window nothing is written and nothing is said; a
/// window with only part of its libraries gets no shortcut, and that is
/// said.
pub fn write(env: &Env<'_>, program_dir: &Path, progress: &mut Progress<'_>) {
    const WITHOUT: &str = "The install is complete without it.";
    let Some(window) = installed_window(program_dir) else {
        return;
    };
    // A window with only part of its libraries cannot start: no shortcut
    // is made to it.
    if let Err(problem) = programs::installed_build(program_dir) {
        progress.warn(format!("No Start menu shortcut was written: {problem}"));
        return;
    }
    let link = match env.start_menu.shortcut_path() {
        Ok(link) => link,
        Err(reason) => {
            progress.warn(format!(
                "The Start menu shortcut was not written: the Start menu's programs folder for \
                 all users cannot be located ({reason}). {WITHOUT}"
            ));
            return;
        }
    };
    let shown = link.display();
    match look(&link) {
        Found::PlainFile | Found::Missing => {}
        Found::Other => {
            progress.warn(format!(
                "The Start menu shortcut {shown} was not written: what stands under its name is \
                 not a plain file (a folder or a link), and install writes through nothing. \
                 {WITHOUT}"
            ));
            return;
        }
        Found::Unreadable(reason) => {
            progress.warn(format!(
                "The Start menu shortcut {shown} was not written: what stands under its name \
                 could not be looked at ({reason}). {WITHOUT}"
            ));
            return;
        }
    }
    match env.start_menu.write_shortcut(&link, &window, program_dir) {
        Ok(()) => progress.say(format!(
            "Wrote the Start menu shortcut {shown}, which starts {}.",
            window.display()
        )),
        Err(reason) => progress.warn(format!(
            "The Start menu shortcut {shown} could not be written: {reason}. {WITHOUT}"
        )),
    }
}

/// Uninstall's removal of the shortcut: only when the entry is a plain
/// file; anything else is left as it is and said. A shortcut that is not
/// there is not mentioned. Returns whether something is still there under
/// the shortcut's name.
pub fn remove(env: &Env<'_>, progress: &mut Progress<'_>) -> bool {
    let link = match env.start_menu.shortcut_path() {
        Ok(link) => link,
        Err(reason) => {
            progress.warn(format!(
                "The Start menu's programs folder for all users cannot be located ({reason}), so \
                 no shortcut was looked for there."
            ));
            return false;
        }
    };
    let shown = link.display();
    match look(&link) {
        Found::Missing => false,
        Found::PlainFile => match std::fs::remove_file(&link) {
            Ok(()) => {
                progress.say(format!("Removed the Start menu shortcut {shown}."));
                false
            }
            Err(e) => {
                progress.warn(format!(
                    "The Start menu shortcut {shown} could not be removed ({e}); it was left in \
                     place."
                ));
                true
            }
        },
        Found::Other => {
            progress.warn(format!(
                "{shown} is not a plain file (a folder or a link), so it was left as it is and \
                 nothing it points to was touched."
            ));
            true
        }
        Found::Unreadable(reason) => {
            progress.warn(format!(
                "The Start menu shortcut {shown} could not be looked at ({reason}), so it was left \
                 as it is."
            ));
            true
        }
    }
}

/// What `status` says about the shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Where the shortcut goes, or why that cannot be worked out.
    pub path: Result<PathBuf, String>,
    /// What stands there; `None` when the path is not known.
    pub found: Option<Found>,
}

/// The shortcut for `status`. Only reads.
pub fn view(env: &Env<'_>) -> View {
    let path = env.start_menu.shortcut_path();
    let found = path.as_deref().ok().map(look);
    View { path, found }
}
