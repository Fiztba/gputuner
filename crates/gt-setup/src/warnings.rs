//! The warnings in install's or uninstall's captured output ("Quiet
//! success" in docs/ARCHITECTURE.md): a page that reports success shows
//! these, and nothing else of the output.
//!
//! A warning is a line that begins with [`WARNING_PREFIX`] and the lines
//! directly after it that begin with two spaces. Everything else is
//! progress, which a page that reports success leaves out.

use gt_platform::WARNING_PREFIX;

/// How a line that carries a warning on begins.
const CONTINUATION: &str = "  ";

/// The warnings in `output`, in the order they were said: each without the
/// prefix, its continuation lines kept as they were written, joined by line
/// ends. A line end may be `\n` or `\r\n`. A warning with no words at all is
/// left out, so that no page shows empty details. Pure.
pub fn warnings(output: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    // Whether the line before was part of a warning, so that an indented
    // line carries it on; after any other line, an indented line is
    // progress.
    let mut open = false;
    for line in output.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix(WARNING_PREFIX) {
            found.push(rest.to_owned());
            open = true;
        } else if open && line.starts_with(CONTINUATION) {
            if let Some(last) = found.last_mut() {
                last.push('\n');
                last.push_str(line);
            }
        } else {
            open = false;
        }
    }
    found.retain(|warning| !warning.trim().is_empty());
    found
}

/// The warnings as the details of a page: separate entries, an empty line
/// between two. Pure.
pub fn text(warnings: &[String]) -> String {
    warnings.join("\n\n")
}
