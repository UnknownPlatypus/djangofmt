//! Neutralize control characters in untrusted text before it is printed to a terminal.

use std::borrow::Cow;
use std::path::Path;

/// `path` as printable text: a file name can hold escape sequences and newlines.
#[must_use]
pub fn display_path(path: &Path) -> Cow<'_, str> {
    sanitize_line(path.to_string_lossy())
}

/// Replace every control character of a single-line text, line breaks included.
#[must_use]
pub fn sanitize_line<'a>(text: impl Into<Cow<'a, str>>) -> Cow<'a, str> {
    replace_controls(text.into(), false)
}

/// Replace the control characters of a multi-line text, keeping its tabs and line breaks.
#[must_use]
pub fn sanitize_multiline<'a>(text: impl Into<Cow<'a, str>>) -> Cow<'a, str> {
    replace_controls(text.into(), true)
}

/// Every replacement is as long as what it replaces, so spans into the text stay valid.
fn replace_controls(text: Cow<'_, str>, multiline: bool) -> Cow<'_, str> {
    let replace = |(index, c): (usize, char)| match c {
        _ if !c.is_control() => c,
        '\n' | '\t' if multiline => c,
        '\r' if multiline && text[index..].starts_with("\r\n") => c,
        // `miette` counts a lone `\r` as a line break, yet prints it raw.
        '\r' if multiline => '\n',
        _ if c.is_ascii() => '?',
        _ => '¿',
    };
    if text.char_indices().all(|entry| replace(entry) == entry.1) {
        return text;
    }
    let replaced: String = text.char_indices().map(replace).collect();
    replaced.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_replaced_without_moving_offsets() {
        let text = "a\u{1b}[31m\u{7f}\u{9b}é\tb\r\nc\rd\n";
        assert_eq!(sanitize_line(text), "a?[31m?¿é?b??c?d?");
        assert_eq!(sanitize_multiline(text), "a?[31m?¿é\tb\r\nc\nd\n");
        assert_eq!(sanitize_line(text).len(), text.len());
    }

    #[test]
    fn clean_text_is_borrowed() {
        assert!(matches!(sanitize_line("é.html"), Cow::Borrowed(_)));
        assert!(matches!(sanitize_multiline("a\r\n\tb"), Cow::Borrowed(_)));
    }
}
