//! The dialog's words: the design's table verbatim, at most three lines a
//! page, no line over 110 characters.

use std::path::Path;

use super::VERSION;
use crate::words::{self, PageKind, CANCEL, CLOSE, COPY_DETAILS, PROCEED};

/// The texts on a page's buttons.
fn buttons(page: &words::Page) -> Vec<&str> {
    page.buttons.iter().map(|button| button.text.as_str()).collect()
}

#[test]
fn the_question_when_nothing_is_installed_is_the_tables() {
    let page = words::question(VERSION, false, String::new());
    assert_eq!(page.kind, PageKind::Question);
    assert_eq!(page.title, "Install GPUTuner 9.8.7?");
    assert_eq!(
        page.lines,
        [
            "Adds the GPUTuner app and a service that starts with Windows.",
            "It comes without warranty. Changing power limits is at your own risk.",
        ]
    );
    assert_eq!(buttons(&page), ["Install", "Cancel"]);
    // Install is the default button, not Cancel.
    assert_eq!(page.default_button, PROCEED);
    assert_eq!(page.buttons[1].id, CANCEL);
}

#[test]
fn the_question_when_a_service_program_is_there_is_the_tables() {
    let page = words::question(VERSION, true, String::new());
    assert_eq!(page.title, "Update GPUTuner to 9.8.7?");
    assert_eq!(
        page.lines,
        [
            "GPUTuner is already installed. Your settings and profiles are kept.",
            "It comes without warranty. Changing power limits is at your own risk.",
        ]
    );
    assert_eq!(buttons(&page), ["Update", "Cancel"]);
    assert_eq!(page.default_button, PROCEED);
}

#[test]
fn the_working_page_is_the_tables() {
    let page = words::working();
    assert_eq!(page.kind, PageKind::Working);
    assert_eq!(page.title, "Installing GPUTuner");
    assert!(page.lines.is_empty());
    // The one button a task dialog needs, disabled while the page shows.
    assert_eq!(buttons(&page), ["Close"]);
    assert_eq!(page.buttons[0].id, CLOSE);
}

#[test]
fn the_end_pages_are_the_tables() {
    let done = words::done("output".into(), true);
    assert_eq!(done.title, "GPUTuner is installed");
    assert_eq!(done.lines, ["Open it from the Start menu."]);
    assert_eq!(buttons(&done), ["Close"]);
    assert_eq!(done.details.as_deref(), Some("output"));
    // Without the window install writes no shortcut.
    let without = words::done("output".into(), false);
    assert_eq!(without.title, "GPUTuner is installed");
    assert_eq!(without.lines, ["The service and the command line are installed."]);
    let running = words::already_running();
    assert_eq!(running.title, "GPUTuner Setup is already running");
    assert_eq!(buttons(&running), ["Close"]);
    let failed = words::failed("output".into());
    assert_eq!(failed.title, "GPUTuner was not installed");
    assert_eq!(failed.lines, ["The details say what was changed and what was not."]);
    assert_eq!(buttons(&failed), ["Copy details", "Close"]);
    assert_eq!(failed.buttons[0].id, COPY_DETAILS);
    assert_eq!(failed.details.as_deref(), Some("output"));
}

#[test]
fn every_page_has_at_most_three_lines_of_at_most_110_characters() {
    for page in words::sample_pages(VERSION) {
        assert!(page.lines.len() <= 3, "{page:?}");
        for line in std::iter::once(&page.title).chain(&page.lines) {
            assert!(line.chars().count() <= 110, "{line}");
            assert!(!line.contains('\n'), "{line}");
        }
        assert!(!page.buttons.is_empty());
        assert!(page.buttons.iter().any(|button| button.id == page.default_button), "{page:?}");
    }
}

#[test]
fn the_more_details_of_the_question_say_where_what_goes_and_how_to_remove_it() {
    let details = words::question_details(
        Path::new(r"C:\Program Files\GPUTuner2"),
        Some(Path::new(r"C:\ProgramData\GPUTuner2")),
    );
    assert!(details.contains(r"Programs: C:\Program Files\GPUTuner2"), "{details}");
    assert!(details.contains(r"C:\ProgramData\GPUTuner2"), "{details}");
    assert!(details.contains("runs as SYSTEM"), "{details}");
    assert!(details.contains("Safe Mode"), "{details}");
    assert!(
        details.contains(r#"& "C:\Program Files\GPUTuner2\gputuner.exe" service uninstall"#),
        "{details}"
    );
    assert_eq!(words::MORE_DETAILS, "More details");
}
