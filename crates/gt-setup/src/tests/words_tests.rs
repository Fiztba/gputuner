//! The dialog's words: the design's table verbatim, at most three lines a
//! page, no line over 110 characters.

use std::path::Path;

use super::VERSION;
use crate::words::{self, Installed, PageKind, CANCEL, CLOSE, COPY_DETAILS, OPEN, PROCEED};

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
            "By continuing, you accept the license terms.",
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
            "By continuing, you accept the license terms.",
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
    let done = words::done("output".into(), &[], Installed::WithShortcut, false, false);
    assert_eq!(done.title, "GPUTuner is installed");
    assert_eq!(done.lines, ["It is also in the Start menu."]);
    // With the window: Open GPUTuner, the default, and Close.
    assert_eq!(buttons(&done), ["Open GPUTuner", "Close"]);
    assert_eq!(done.buttons[0].id, OPEN);
    assert_eq!(done.default_button, OPEN);
    // A page that reports success has no "More details".
    assert_eq!(done.details, None);
    // Without the window install writes no shortcut.
    let without = words::done("output".into(), &[], Installed::WithoutWindow, false, false);
    assert_eq!(without.title, "GPUTuner is installed");
    assert_eq!(without.lines, ["The service and the command line are installed."]);
    assert_eq!(buttons(&without), ["Close"]);
    assert_eq!(without.default_button, CLOSE);
    assert_eq!(without.details, None);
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
fn details_come_back_on_the_success_pages_only_with_the_option() {
    for installed in [Installed::WithShortcut, Installed::WithoutWindow] {
        let page = words::done("output".into(), &[], installed.clone(), true, false);
        assert_eq!(page.details.as_deref(), Some("output"), "{installed:?}");
        // Still a success page: no Copy details.
        assert!(!page.buttons.iter().any(|button| button.id == COPY_DETAILS));
    }
    assert_eq!(words::removed("output".into(), &[], false, false).details, None);
    let removed = words::removed("output".into(), &[], true, false);
    assert_eq!(removed.details.as_deref(), Some("output"));
}

/// A missing shortcut, with the setup's own sentence.
fn without_shortcut() -> Installed {
    Installed::WithoutShortcut { missing: "the setup's sentence".into() }
}

/// Two warnings, the first with a continuation line.
fn two_warnings() -> Vec<String> {
    vec!["first\n  carried on".to_owned(), "second".to_owned()]
}

#[test]
fn a_missing_start_menu_entry_without_warnings_has_the_setups_sentence_as_details() {
    let page = words::done("the whole log".into(), &[], without_shortcut(), false, false);
    assert_eq!(page.title, "GPUTuner is installed");
    // In place of the Start menu's line, and no warnings line.
    assert_eq!(page.lines, ["No Start menu entry could be made. The details say why."]);
    assert_eq!(page.details.as_deref(), Some("the setup's sentence"));
    assert_eq!(buttons(&page), ["Copy details", "Open GPUTuner", "Close"]);
    assert_eq!(page.default_button, OPEN);
    assert!(!page.failure);
    // With --details: the whole log, the line unchanged.
    let with = words::done("the whole log".into(), &[], without_shortcut(), true, false);
    assert_eq!(with.lines, page.lines);
    assert_eq!(with.details.as_deref(), Some("the whole log"));
}

#[test]
fn a_missing_start_menu_entry_with_warnings_has_them_all_and_one_line() {
    let page = words::done("the whole log".into(), &two_warnings(), without_shortcut(), false, false);
    // One line: the details hold the setup's sentence, so that they say why
    // whatever the warnings are about, and then every warning.
    assert_eq!(page.lines, ["No Start menu entry could be made. The details say why."]);
    assert_eq!(
        page.details.as_deref(),
        Some("the setup's sentence\n\nfirst\n  carried on\n\nsecond")
    );
    assert_eq!(buttons(&page), ["Copy details", "Open GPUTuner", "Close"]);
    assert_eq!(page.default_button, OPEN);
}

#[test]
fn a_missing_start_menu_entry_never_has_empty_details() {
    let blank = Installed::WithoutShortcut { missing: String::new() };
    // The setup always has a sentence; were it empty, no empty details.
    let page = words::done(String::new(), &[], blank.clone(), false, false);
    assert_eq!(page.details, None);
    assert_eq!(buttons(&page), ["Open GPUTuner", "Close"]);
    // --details with an empty log falls back to the sentence.
    let page = words::done("  \n".into(), &[], without_shortcut(), true, false);
    assert_eq!(page.details.as_deref(), Some("the setup's sentence"));
}

#[test]
fn a_success_with_warnings_gains_the_line_and_details_with_copy() {
    for (installed, line, offers_open) in [
        (Installed::WithShortcut, "It is also in the Start menu.", true),
        (Installed::WithoutWindow, "The service and the command line are installed.", false),
    ] {
        let page = words::done("the whole log".into(), &two_warnings(), installed, false, false);
        assert_eq!(page.title, "GPUTuner is installed");
        assert_eq!(page.lines, [line, "Something did not go as intended. The details say what."]);
        assert_eq!(page.details.as_deref(), Some("first\n  carried on\n\nsecond"), "{line}");
        assert_eq!(page.buttons[0].id, COPY_DETAILS);
        if offers_open {
            assert_eq!(buttons(&page), ["Copy details", "Open GPUTuner", "Close"]);
            assert_eq!(page.default_button, OPEN);
        } else {
            assert_eq!(buttons(&page), ["Copy details", "Close"]);
            assert_eq!(page.default_button, CLOSE);
        }
        assert!(!page.failure);
    }
    let removed = words::removed("the whole log".into(), &two_warnings(), false, false);
    assert_eq!(removed.title, "GPUTuner is removed");
    assert_eq!(
        removed.lines,
        ["Restart Windows to finish.", "Something did not go as intended. The details say what."]
    );
    assert_eq!(removed.details.as_deref(), Some("first\n  carried on\n\nsecond"));
    assert_eq!(buttons(&removed), ["Copy details", "Close"]);
    assert_eq!(removed.default_button, CLOSE);
    assert_eq!(removed.window_title, words::REMOVE_WINDOW_TITLE);
    assert!(!removed.failure);
}

#[test]
fn with_the_option_a_success_with_warnings_has_the_whole_log_and_the_line() {
    let page = words::done("the whole log".into(), &two_warnings(), Installed::WithShortcut, true, false);
    assert_eq!(page.lines.len(), 2);
    assert_eq!(page.lines[1], words::WARNINGS_LINE);
    assert_eq!(page.details.as_deref(), Some("the whole log"));
    let removed = words::removed("the whole log".into(), &two_warnings(), true, false);
    assert_eq!(removed.lines[1], words::WARNINGS_LINE);
    assert_eq!(removed.details.as_deref(), Some("the whole log"));
}

#[test]
fn a_success_without_warnings_has_no_details_and_no_extra_line() {
    for installed in [Installed::WithShortcut, Installed::WithoutWindow] {
        let page = words::done("the whole log".into(), &[], installed, false, false);
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.details, None);
        assert!(!page.buttons.iter().any(|button| button.id == COPY_DETAILS));
    }
    let removed = words::removed("the whole log".into(), &[], false, false);
    assert_eq!(removed.lines, ["Restart Windows to finish."]);
    assert_eq!(removed.details, None);
    assert_eq!(buttons(&removed), ["Close"]);
}

#[test]
fn the_page_that_says_the_window_could_not_be_opened_is_the_contracts() {
    let page = words::not_opened("the reason".into(), &[], None);
    assert_eq!(page.kind, PageKind::End);
    assert_eq!(page.title, "GPUTuner is installed");
    assert_eq!(page.lines, ["It could not be opened from here. Open it from the Start menu."]);
    assert_eq!(buttons(&page), ["Close"]);
    assert_eq!(page.default_button, CLOSE);
    // The reason alone.
    assert_eq!(page.details.as_deref(), Some("the reason"));
    assert!(!page.failure);
    // With --details, install's output after the reason.
    let with = words::not_opened("the reason".into(), &[], Some("install's output"));
    assert_eq!(with.details.as_deref(), Some("the reason\n\ninstall's output"));
    let empty = words::not_opened("the reason".into(), &[], Some(""));
    assert_eq!(empty.details.as_deref(), Some("the reason"));
    // With warnings: they come after the reason, with Copy details; the
    // line is unchanged.
    let warned = words::not_opened("the reason".into(), &two_warnings(), None);
    assert_eq!(warned.lines, page.lines);
    assert_eq!(warned.details.as_deref(), Some("the reason\n\nfirst\n  carried on\n\nsecond"));
    assert_eq!(buttons(&warned), ["Copy details", "Close"]);
    assert_eq!(warned.default_button, CLOSE);
    // With --details too: the reason and the whole output, which holds them.
    let both = words::not_opened("the reason".into(), &two_warnings(), Some("install's output"));
    assert_eq!(both.details.as_deref(), Some("the reason\n\ninstall's output"));
}

#[test]
fn the_removals_pages_are_the_tables() {
    let question = words::remove_question("details".into(), false);
    assert_eq!(question.kind, PageKind::Question);
    assert_eq!(question.title, "Remove GPUTuner?");
    assert_eq!(
        question.lines,
        ["Removes the GPUTuner app and its service.", "Your settings and profiles are kept."]
    );
    assert_eq!(buttons(&question), ["Remove", "Cancel"]);
    // Remove is the default button, as Install is in the setup.
    assert_eq!(question.default_button, PROCEED);
    assert_eq!(question.buttons[1].id, CANCEL);

    let preparing = words::preparing();
    assert_eq!(preparing.title, "Preparing to remove GPUTuner");
    assert_eq!(preparing, words::Page { title: preparing.title.clone(), ..words::removing() });

    let working = words::removing();
    assert_eq!(working.kind, PageKind::Working);
    assert_eq!(working.title, "Removing GPUTuner");
    assert!(working.lines.is_empty());
    assert_eq!(buttons(&working), ["Close"]);

    let done = words::removed("output".into(), &[], false, false);
    assert_eq!(done.title, "GPUTuner is removed");
    assert_eq!(done.lines, ["Restart Windows to finish."]);
    assert_eq!(buttons(&done), ["Close"]);
    assert_eq!(done.details, None);

    let failed = words::not_removed("output".into());
    assert_eq!(failed.title, "GPUTuner was not removed");
    assert_eq!(failed.lines, ["The details say what was changed and what was not."]);
    assert_eq!(buttons(&failed), ["Copy details", "Close"]);
    assert_eq!(failed.default_button, CLOSE);
    assert!(failed.failure);

    let none = words::not_installed("where".into());
    assert_eq!(none.title, "GPUTuner is not installed");
    assert_eq!(none.lines, ["There is nothing to remove."]);
    assert_eq!(buttons(&none), ["Close"]);
    // Where it looked, then the entry that may still be listed and how to
    // clear everything.
    let details = none.details.clone().unwrap();
    assert!(details.starts_with("where\n\n"), "{details}");
    assert!(details.contains("listed under Installed apps"), "{details}");
    assert!(details.contains("take the entry off the list"), "{details}");
    assert!(details.contains("Installing GPUTuner again and then removing it clears everything."));

    // Every page of the removal carries the remove program's window title.
    for page in [
        preparing,
        question,
        working,
        done,
        failed,
        none,
        words::files_missing("where".into()),
        words::remove_no_rights(),
        words::remove_already_running(),
    ] {
        assert_eq!(page.window_title, words::REMOVE_WINDOW_TITLE, "{page:?}");
    }
    assert_eq!(words::REMOVE_WINDOW_TITLE, "Remove GPUTuner");
    let installed = words::done(String::new(), &[], Installed::WithShortcut, false, false);
    assert_eq!(installed.window_title, words::WINDOW_TITLE);
}

#[test]
fn the_removals_question_when_the_driver_reloads_gains_the_line_and_the_warning_sign() {
    let before = words::remove_question("details".into(), false);
    assert!(!before.warning);
    let page = words::remove_question("details".into(), true);
    assert_eq!(page.kind, PageKind::Question);
    assert_eq!(page.title, "Remove GPUTuner?");
    assert_eq!(
        page.lines,
        [
            "Removes the GPUTuner app and its service.",
            "Your settings and profiles are kept.",
            "The graphics driver reloads: the screen may go black for a few seconds, and a running \
             game may close.",
        ]
    );
    assert_eq!(page.lines[2], words::RELOAD_LINE);
    assert!(page.warning);
    assert!(!page.failure);
    // Remove stays the default, Cancel as before; the details unchanged.
    assert_eq!(buttons(&page), ["Remove", "Cancel"]);
    assert_eq!(page.default_button, PROCEED);
    assert_eq!(page.buttons[1].id, CANCEL);
    assert_eq!(page.details.as_deref(), Some("details"));
    assert_eq!(page.window_title, words::REMOVE_WINDOW_TITLE);
}

#[test]
fn the_removed_page_names_the_last_files_when_the_driver_holds_nothing() {
    let page = words::removed("output".into(), &[], false, true);
    assert_eq!(page.title, "GPUTuner is removed");
    assert_eq!(page.lines, ["Its last files are deleted when Windows next restarts."]);
    assert_eq!(page.details, None);
    assert_eq!(buttons(&page), ["Close"]);
    assert!(!page.warning && !page.failure);
    // With warnings the line is the restart's, whatever the driver holds: a
    // warning may be that a file could not be registered for the restart.
    // Then the warnings' line, and the warnings with Copy.
    let warned = words::removed("output".into(), &two_warnings(), false, true);
    assert_eq!(
        warned.lines,
        ["Restart Windows to finish.", "Something did not go as intended. The details say what."]
    );
    assert_eq!(warned.details.as_deref(), Some("first\n  carried on\n\nsecond"));
    assert_eq!(buttons(&warned), ["Copy details", "Close"]);
    // With --details: the whole log.
    let with = words::removed("output".into(), &[], true, true);
    assert_eq!(with.details.as_deref(), Some("output"));
    assert_eq!(words::RESTART_LINE, "Restart Windows to finish.");
    assert_eq!(words::LAST_FILES_LINE, "Its last files are deleted when Windows next restarts.");
}

#[test]
fn only_the_question_that_reloads_shows_the_warning_sign() {
    let pages = words::sample_pages(VERSION);
    let warned: Vec<&words::Page> = pages.iter().filter(|page| page.warning).collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert_eq!(warned[0].title, "Remove GPUTuner?");
    assert_eq!(warned[0].lines.last().map(String::as_str), Some(words::RELOAD_LINE));
    // And the preview has the removed page with the new line, which never
    // stands beside the warnings' line.
    let last_files: Vec<&words::Page> = pages
        .iter()
        .filter(|page| page.title == "GPUTuner is removed")
        .filter(|page| page.lines[0] == words::LAST_FILES_LINE)
        .collect();
    assert_eq!(last_files.len(), 1);
    assert_eq!(last_files[0].lines.len(), 1);
}

#[test]
fn the_more_details_of_the_removals_question_say_what_goes_and_where_the_data_stays() {
    let details = words::remove_question_details(
        Path::new(r"C:\Program Files\GPUTuner2"),
        Some(Path::new(r"C:\ProgramData\GPUTuner2")),
    );
    assert!(details.contains(r"the programs in C:\Program Files\GPUTuner2"), "{details}");
    assert!(details.contains("the service"), "{details}");
    assert!(details.contains("Installed apps"), "{details}");
    assert!(details.contains(r"Kept: settings, profiles and the service log, in C:\ProgramData\GPUTuner2"), "{details}");
    assert!(details.contains("when Windows restarts"), "{details}");
    let unknown = words::remove_question_details(Path::new(r"C:\Program Files\GPUTuner2"), None);
    assert!(unknown.contains("the GPUTuner2 folder in ProgramData"), "{unknown}");
}

#[test]
fn the_preview_shows_the_new_pages() {
    let pages = words::sample_pages(VERSION);
    let titles: Vec<&str> = pages.iter().map(|page| page.title.as_str()).collect();
    for title in [
        "Remove GPUTuner?",
        "Removing GPUTuner",
        "GPUTuner is removed",
        "GPUTuner was not removed",
        "GPUTuner is not installed",
    ] {
        assert!(titles.contains(&title), "{title}: {titles:?}");
    }
    assert!(pages.iter().any(|page| buttons(page) == ["Open GPUTuner", "Close"]));
    assert!(pages.iter().any(|page| page.lines
        == ["It could not be opened from here. Open it from the Start menu."]));
    // Each success page both ways: without and with --details.
    for (title, line) in [
        ("GPUTuner is installed", "It is also in the Start menu."),
        ("GPUTuner is installed", "The service and the command line are installed."),
        ("GPUTuner is removed", "Restart Windows to finish."),
        ("GPUTuner is installed", "It could not be opened from here. Open it from the Start menu."),
    ] {
        let found: Vec<bool> = pages
            .iter()
            .filter(|page| page.title == title && page.lines == [line])
            .map(|page| page.details.is_some())
            .collect();
        let expected = if line.starts_with("It could not") {
            // Details always (the reason): alone, with output, with warnings.
            vec![true, true, true]
        } else {
            vec![false, true]
        };
        assert_eq!(found, expected, "{line}");
        // And once with warnings, taken out of a captured output: the
        // warnings line, and the warnings alone as details.
        if !line.starts_with("It could not") {
            let warned: Vec<&words::Page> = pages
                .iter()
                .filter(|page| page.title == title && page.lines == [line, words::WARNINGS_LINE])
                .collect();
            assert_eq!(warned.len(), 1, "{line}");
            let details = warned[0].details.clone().unwrap();
            assert!(!details.contains("Warning: "), "{details}");
            assert!(details.contains("\n\n"), "two warnings: {details}");
            assert_eq!(warned[0].buttons[0].id, COPY_DETAILS);
        }
    }
    // The missing shortcut: install's warning, the setup's own sentence,
    // and install's warning among others; one line each time.
    let missing: Vec<String> = pages
        .iter()
        .filter(|page| page.lines == ["No Start menu entry could be made. The details say why."])
        .map(|page| page.details.clone().unwrap())
        .collect();
    assert_eq!(missing.len(), 3, "{missing:?}");
    assert!(missing[0].starts_with("The Start menu shortcut "), "{}", missing[0]);
    assert!(missing[0].contains("could not be written"), "{}", missing[0]);
    assert!(missing[1].ends_with("is not there after install."), "{}", missing[1]);
    assert!(missing[2].contains("Installed apps"), "{}", missing[2]);
    assert!(missing.iter().all(|details| !details.contains("Warning: ")));
}

#[test]
fn the_setups_sentence_names_the_shortcut() {
    let path = r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\GPUTuner.lnk";
    assert_eq!(
        words::shortcut_not_there(Ok(Path::new(path).to_path_buf())),
        format!("The Start menu shortcut {path} is not there after install.")
    );
    let unknown = words::shortcut_not_there(Err("SHGetKnownFolderPath failed".into()));
    let start = "The Start menu shortcut GPUTuner.lnk is not there after install";
    assert!(unknown.starts_with(start), "{unknown}");
    assert!(unknown.contains("SHGetKnownFolderPath failed"), "{unknown}");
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
    // Removal: under Windows' "Installed apps" first, the command second.
    let apps = details.find("Installed apps").expect(&details);
    let command = details
        .find(r#"& "C:\Program Files\GPUTuner2\gputuner.exe" service uninstall"#)
        .expect(&details);
    assert!(apps < command, "{details}");
    assert!(details.contains(r#"Command Prompt: "C:\Program Files\GPUTuner2\gputuner.exe" service uninstall"#));
    assert_eq!(words::MORE_DETAILS, "More details");
}
