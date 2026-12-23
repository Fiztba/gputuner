//! Folders an interrupted setup left: removed only when they pass the trust
//! check and hold nothing but plain files with payload names; any other is
//! named and left as it is.

use gt_platform::{CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WINDOW_LIBRARY_NAMES};

use super::{hold_open, icacls, junction, names_in, Temp, OUTSIDER};
use crate::unpack::{clear_leftovers, unpack_dir, unpack_prefix};

#[test]
fn the_unpack_folder_sits_beside_the_program_folder() {
    let program_dir = std::path::Path::new(r"C:\Program Files\GPUTuner2");
    assert_eq!(unpack_prefix(program_dir).unwrap(), "GPUTuner2-setup.");
    assert_eq!(
        unpack_dir(program_dir, "0123456789abcdef").unwrap(),
        std::path::PathBuf::from(r"C:\Program Files\GPUTuner2-setup.0123456789abcdef")
    );
    for bad in ["", "0123", "0123456789abcdeg", "..\\..\\01234567", "0123456789abcdef0"] {
        assert_eq!(unpack_dir(program_dir, bad), None, "{bad}");
    }
    assert_eq!(unpack_dir(std::path::Path::new(r"C:\"), "0123456789abcdef"), None);
}

#[test]
fn a_trusted_leftover_with_payload_names_only_is_removed() {
    let temp = Temp::new("left-ok");
    let parent = temp.dir("Program Files");
    let program_dir = parent.join("GPUTuner2");
    let left = temp.dir("Program Files/GPUTuner2-setup.1111111111111111");
    // The remove program is a payload name too.
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_LIBRARY_NAMES[0]] {
        std::fs::write(left.join(name), b"x").unwrap();
    }
    // Names compare without regard to case.
    std::fs::write(left.join("GPUTuner-Window.EXE"), b"x").unwrap();
    let empty = temp.dir("Program Files/GPUTuner2-setup.2222222222222222");
    let leftovers = clear_leftovers(&program_dir, &temp.trust);
    assert_eq!(leftovers.removed, vec![left.clone(), empty.clone()]);
    assert!(leftovers.left.is_empty(), "{:?}", leftovers.left);
    assert!(names_in(&parent).is_empty());
}

#[test]
fn a_leftover_that_fails_the_trust_check_is_named_and_left() {
    let temp = Temp::new("left-untrusted");
    let parent = temp.dir("Program Files");
    let left = temp.dir("Program Files/GPUTuner2-setup.3333333333333333");
    std::fs::write(left.join(CLI_EXE_NAME), b"x").unwrap();
    icacls(&left, &["/grant", &format!("*{OUTSIDER}:(W)")]);
    let leftovers = clear_leftovers(&parent.join("GPUTuner2"), &temp.trust);
    assert!(leftovers.removed.is_empty());
    assert_eq!(leftovers.left.len(), 1);
    assert!(leftovers.left[0].contains(&left.display().to_string()), "{:?}", leftovers.left);
    assert!(leftovers.left[0].contains(OUTSIDER), "{:?}", leftovers.left);
    assert_eq!(names_in(&left), vec![CLI_EXE_NAME.to_owned()]);
}

#[test]
fn a_leftover_holding_anything_else_is_named_and_left_whole() {
    let temp = Temp::new("left-stranger");
    let parent = temp.dir("Program Files");
    let with_file = temp.dir("Program Files/GPUTuner2-setup.4444444444444444");
    std::fs::write(with_file.join(CLI_EXE_NAME), b"x").unwrap();
    std::fs::write(with_file.join("notes.txt"), b"mine").unwrap();
    let with_folder = temp.dir("Program Files/GPUTuner2-setup.5555555555555555");
    std::fs::create_dir(with_folder.join(SERVICE_EXE_NAME)).unwrap();
    let leftovers = clear_leftovers(&parent.join("GPUTuner2"), &temp.trust);
    assert!(leftovers.removed.is_empty());
    assert_eq!(leftovers.left.len(), 2, "{:?}", leftovers.left);
    assert!(leftovers.left[0].contains("notes.txt"));
    assert!(leftovers.left[1].contains(SERVICE_EXE_NAME));
    assert_eq!(names_in(&with_file), vec![CLI_EXE_NAME.to_owned(), "notes.txt".to_owned()]);
    assert_eq!(names_in(&with_folder), vec![SERVICE_EXE_NAME.to_owned()]);
}

#[test]
fn a_leftover_whose_command_line_program_is_in_use_is_left_untouched() {
    let temp = Temp::new("left-inuse");
    let parent = temp.dir("Program Files");
    let left = temp.dir("Program Files/GPUTuner2-setup.6666666666666666");
    for name in [SERVICE_EXE_NAME, CLI_EXE_NAME, WINDOW_LIBRARY_NAMES[1]] {
        std::fs::write(left.join(name), b"x").unwrap();
    }
    // Another setup's install runs from it: its gputuner.exe is held.
    let held = hold_open(&left.join(CLI_EXE_NAME));
    let leftovers = clear_leftovers(&parent.join("GPUTuner2"), &temp.trust);
    drop(held);
    assert!(leftovers.removed.is_empty());
    assert_eq!(leftovers.left.len(), 1);
    assert!(leftovers.left[0].contains("in use"), "{:?}", leftovers.left);
    assert!(leftovers.left[0].contains(&left.display().to_string()));
    // Nothing in it was touched, the service program included.
    let mut expected = vec![CLI_EXE_NAME.to_owned(), SERVICE_EXE_NAME.to_owned(), WINDOW_LIBRARY_NAMES[1].to_owned()];
    expected.sort();
    assert_eq!(names_in(&left), expected);
}

#[test]
fn a_leftover_that_is_itself_a_junction_is_named_and_left_and_not_followed() {
    let temp = Temp::new("left-junction");
    let parent = temp.dir("Program Files");
    let target = temp.dir("elsewhere");
    std::fs::write(target.join(CLI_EXE_NAME), b"not the setup's").unwrap();
    let link = parent.join("GPUTuner2-setup.7777777777777777");
    junction(&link, &target);
    let leftovers = clear_leftovers(&parent.join("GPUTuner2"), &temp.trust);
    assert!(leftovers.removed.is_empty());
    assert_eq!(leftovers.left.len(), 1);
    assert!(leftovers.left[0].contains("junction or link"), "{:?}", leftovers.left);
    assert!(std::fs::symlink_metadata(&link).is_ok());
    assert_eq!(names_in(&target), vec![CLI_EXE_NAME.to_owned()]);
}

#[test]
fn a_leftover_that_holds_a_link_is_named_and_left() {
    let temp = Temp::new("left-holdslink");
    let parent = temp.dir("Program Files");
    let target = temp.dir("elsewhere");
    let left = temp.dir("Program Files/GPUTuner2-setup.8888888888888888");
    std::fs::write(left.join(CLI_EXE_NAME), b"x").unwrap();
    junction(&left.join(SERVICE_EXE_NAME), &target);
    let leftovers = clear_leftovers(&parent.join("GPUTuner2"), &temp.trust);
    assert!(leftovers.removed.is_empty());
    assert_eq!(leftovers.left.len(), 1);
    assert!(leftovers.left[0].contains("not a plain file"), "{:?}", leftovers.left);
    let mut expected = vec![CLI_EXE_NAME.to_owned(), SERVICE_EXE_NAME.to_owned()];
    expected.sort();
    assert_eq!(names_in(&left), expected);
    assert!(target.is_dir());
}

#[test]
fn folders_of_other_names_are_not_looked_at() {
    let temp = Temp::new("left-other");
    let parent = temp.dir("Program Files");
    let staged = temp.dir("Program Files/GPUTuner2-staged");
    std::fs::write(staged.join(CLI_EXE_NAME), b"x").unwrap();
    let program = temp.dir("Program Files/GPUTuner2");
    std::fs::write(program.join(CLI_EXE_NAME), b"x").unwrap();
    let leftovers = clear_leftovers(&program, &temp.trust);
    assert_eq!(leftovers, Default::default());
    assert_eq!(names_in(&parent), vec!["GPUTuner2".to_owned(), "GPUTuner2-staged".to_owned()]);
}
