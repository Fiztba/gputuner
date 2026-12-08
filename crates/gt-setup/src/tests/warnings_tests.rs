//! The warnings taken out of install's or uninstall's captured output: a
//! line that begins with the prefix, and the lines directly after it that
//! begin with two spaces.

use gt_platform::WARNING_PREFIX;

use crate::warnings::{text, warnings};

#[test]
fn the_prefix_is_the_platforms() {
    assert_eq!(WARNING_PREFIX, "Warning: ");
}

#[test]
fn output_without_a_warning_gives_none() {
    assert!(warnings("").is_empty());
    assert!(warnings("\n\n").is_empty());
    assert!(warnings("Installing.\nThe service is running.\n  indented progress\n").is_empty());
}

#[test]
fn one_warning_comes_without_the_prefix() {
    let output = "Installing.\nWarning: The entry could not be written: denied.\nDone.\n";
    assert_eq!(warnings(output), ["The entry could not be written: denied."]);
}

#[test]
fn several_warnings_come_in_the_order_they_were_said() {
    let output = "a\nWarning: first\nb\nWarning: second\nWarning: third\nc\n";
    assert_eq!(warnings(output), ["first", "second", "third"]);
}

#[test]
fn a_warnings_continuation_lines_are_kept_as_written() {
    let output = "progress\nWarning: first line\n  second line\n    deeper line\nprogress again\n";
    assert_eq!(warnings(output), ["first line\n  second line\n    deeper line"]);
}

#[test]
fn a_continuation_ends_at_the_first_line_that_is_not_indented() {
    let output = "Warning: one\n  more\n\n  not part of it\nWarning: two\n";
    assert_eq!(warnings(output), ["one\n  more", "two"]);
}

#[test]
fn the_prefix_in_the_middle_of_a_line_is_not_a_warning() {
    let output = "The log says Warning: something\n Warning: one space\n  Warning: two spaces\n";
    assert!(warnings(output).is_empty(), "{:?}", warnings(output));
    // Case matters, and the space after the colon is part of the prefix.
    assert!(warnings("warning: low\nWARNING: up\nWarning:none\n").is_empty());
}

#[test]
fn a_warning_on_the_last_line_without_a_line_end_is_found() {
    assert_eq!(warnings("progress\nWarning: the last"), ["the last"]);
    assert_eq!(warnings("Warning: a\n  b"), ["a\n  b"]);
}

#[test]
fn crlf_line_ends_are_not_part_of_the_warning() {
    let output = "progress\r\nWarning: first\r\n  more\r\nprogress\r\nWarning: second\r\n";
    assert_eq!(warnings(output), ["first\n  more", "second"]);
}

#[test]
fn an_indented_line_after_progress_is_not_part_of_a_warning() {
    let output = "Warning: one\nprogress\n  indented progress\n";
    assert_eq!(warnings(output), ["one"]);
}

#[test]
fn a_warning_without_words_is_left_out() {
    assert!(warnings("Warning: \nWarning:    \n").is_empty());
    assert_eq!(warnings("Warning: \nWarning: real\n"), ["real"]);
}

#[test]
fn the_text_separates_the_warnings_by_an_empty_line() {
    let found = warnings("Warning: one\n  more\nWarning: two\n");
    assert_eq!(text(&found), "one\n  more\n\ntwo");
    assert_eq!(text(&[]), "");
}
