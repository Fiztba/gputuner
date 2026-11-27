//! Text that came from outside this program, made fit for one line of a log
//! or of a terminal.
//!
//! A client, a file or the registry can hand over any characters. A line
//! break lets it write a line that reads as the service's own; so do the
//! characters that are no control characters and still end a line in some
//! viewers (the line and paragraph separators), reorder what is shown (the
//! bidirectional formatting characters) or hide text (the zero-width ones).
//! Everything here is pure.

/// Whether `c` is not a control character and still changes how a line
/// looks: it hides text or reorders it, or ends the line in some viewers
/// (the soft hyphen, the zero-width and bidirectional formatting characters,
/// the line and paragraph separators, the byte order mark).
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Whether `c` must not reach a line as it is: a control character (a line
/// break and a tab among them) or one of [`is_invisible`].
pub fn breaks_a_line(c: char) -> bool {
    c.is_control() || is_invisible(c)
}

/// `text` as one line: every character of [`breaks_a_line`] has become a
/// space, and everything else is as it was.
pub fn one_line(text: &str) -> String {
    text.chars().map(|c| if breaks_a_line(c) { ' ' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_stays_one_line_whatever_it_is_given() {
        assert_eq!(one_line("plain text, 100 %, 85 °C"), "plain text, 100 %, 85 °C");
        assert_eq!(one_line("a\r\nb\tc\0d\u{1b}[31m"), "a  b c d [31m");
        // No control characters, and still a second line in some viewers.
        assert_eq!(
            one_line("g0\u{2028}2026-11-27T00:00:00Z gputuner-service stopping\u{2029}x"),
            "g0 2026-11-27T00:00:00Z gputuner-service stopping x"
        );
        // Reordering and hiding.
        assert_eq!(one_line("exe.\u{202e}cod\u{202c}"), "exe. cod ");
        assert_eq!(one_line("a\u{200b}b\u{feff}c\u{2066}d\u{2069}e\u{ad}f"), "a b c d e f");
        // The C1 controls count as well.
        assert_eq!(one_line("a\u{85}b\u{9b}c"), "a b c");
    }

    #[test]
    fn ordinary_letters_of_any_script_are_left_alone() {
        for text in ["Größe", "résumé", "日本語", "Ελληνικά", "emoji 🙂", "a\u{a0}b"] {
            assert_eq!(one_line(text), text);
            assert!(!text.chars().any(breaks_a_line), "{text}");
        }
    }
}
