//! Make untrusted strings safe to print to a terminal.
//!
//! Process names, command lines, paths, container names and similar data are
//! controlled by other users (or by whoever named a file or a container).
//! Printed verbatim they could smuggle escape sequences — OSC 52 clipboard
//! writes, title changes, cursor movement — straight to the user's terminal,
//! and bidi overrides could make a string display as something it isn't.
//!
//! The collector runs everything it hands to a frontend through
//! [`sanitize_display`] / [`sanitize_string`], so frontends can render
//! snapshot strings as-is.

use std::borrow::Cow;

/// The character that replaces anything unsafe to print.
const REPLACEMENT: char = '?';

/// Whether `c` must not reach a terminal verbatim.
///
/// Covers all C0/C1 control characters (ESC, BEL, CSI `U+009B`, newlines,
/// tabs, …) and the Unicode bidi embedding/override/isolate controls.
fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Replace every control or bidi-override character in `s` with `?`.
///
/// Borrows when `s` is already clean, so the common case does not allocate.
///
/// # Examples
///
/// ```
/// use raptop_core::sanitize::sanitize_display;
///
/// assert_eq!(sanitize_display("sleep"), "sleep");
/// assert_eq!(sanitize_display("\x1b]0;pwned\x07"), "?]0;pwned?");
/// ```
pub fn sanitize_display(s: &str) -> Cow<'_, str> {
    if s.chars().any(is_unsafe) {
        Cow::Owned(
            s.chars()
                .map(|c| if is_unsafe(c) { REPLACEMENT } else { c })
                .collect(),
        )
    } else {
        Cow::Borrowed(s)
    }
}

/// Owned variant of [`sanitize_display`]: returns `s` itself when it is clean.
///
/// # Examples
///
/// ```
/// use raptop_core::sanitize::sanitize_string;
///
/// assert_eq!(sanitize_string("a\tb".to_string()), "a?b");
/// ```
pub fn sanitize_string(s: String) -> String {
    match sanitize_display(&s) {
        Cow::Borrowed(_) => s,
        Cow::Owned(clean) => clean,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_display_clean_string_is_borrowed() {
        assert!(matches!(
            sanitize_display("/home/u/Überweisungen/日本語"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn test_sanitize_display_replaces_osc_sequence() {
        assert_eq!(sanitize_display("\x1b]0;x\x07"), "?]0;x?");
    }

    #[test]
    fn test_sanitize_display_replaces_c1_csi() {
        assert_eq!(sanitize_display("a\u{9b}2Jb"), "a?2Jb");
    }

    #[test]
    fn test_sanitize_display_replaces_newlines_and_tabs() {
        assert_eq!(sanitize_display("a\nb\rc\td"), "a?b?c?d");
    }

    #[test]
    fn test_sanitize_display_replaces_bidi_overrides() {
        assert_eq!(sanitize_display("x\u{202E}y\u{2066}z\u{2069}"), "x?y?z?");
    }

    #[test]
    fn test_sanitize_string_keeps_clean_allocation() {
        let s = String::from("bash");
        let ptr = s.as_ptr();
        let out = sanitize_string(s);
        assert_eq!(out.as_ptr(), ptr);
    }
}
