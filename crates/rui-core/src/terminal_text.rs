/// Neutralizes control characters in untrusted text before it reaches the
/// terminal, where ESC/BEL/C1 characters would be interpreted as escape sequences.
/// Keeps `\n` and `\t`, drops `\r`, and replaces the rest with U+FFFD.
pub fn strip_control_chars(s: &str) -> String {
    let is_unsafe = |c: char| c.is_control() && c != '\n' && c != '\t';
    if !s.contains(is_unsafe) {
        return s.to_string();
    }
    s.chars()
        .filter(|&c| c != '\r')
        .map(|c| if is_unsafe(c) { '\u{FFFD}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_control_chars_replaces_c0_c1_and_del() {
        assert_eq!(
            strip_control_chars("a\x1b]52;c;SGVsbG8=\x07b"),
            "a\u{FFFD}]52;c;SGVsbG8=\u{FFFD}b"
        );
        assert_eq!(strip_control_chars("\u{9b}31m"), "\u{FFFD}31m");
        assert_eq!(strip_control_chars("x\x7fy\x00z"), "x\u{FFFD}y\u{FFFD}z");
    }

    #[test]
    fn strip_control_chars_keeps_printable_text_newlines_and_tabs() {
        let text = "日本語 😀 a\tb\nc";
        assert_eq!(strip_control_chars(text), text);
    }

    #[test]
    fn strip_control_chars_drops_carriage_returns() {
        assert_eq!(strip_control_chars("one\r\ntwo\rthree"), "one\ntwothree");
    }
}
