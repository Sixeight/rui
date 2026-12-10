/// Tokenize a string for diff comparison.
///
/// Splits into identifier tokens (alphanumeric + underscore), whitespace runs,
/// and individual punctuation characters. CRLF is treated as a single token.
pub fn tokenize_for_diff(s: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    tokenize_for_diff_into(s, &mut tokens);
    tokens
}

pub(crate) fn tokenize_for_diff_into<'a>(s: &'a str, tokens: &mut Vec<&'a str>) {
    let bytes = s.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        let byte = bytes[start];
        let ch = if byte.is_ascii() {
            char::from(byte)
        } else {
            let Some(ch) = s[start..].chars().next() else {
                break;
            };
            ch
        };
        let mut end = start + ch.len_utf8();
        if byte == b'\r' {
            if bytes.get(end) == Some(&b'\n') {
                end += 1;
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            while end < bytes.len() {
                let next = bytes[end];
                if next.is_ascii() {
                    if next.is_ascii_alphanumeric() || next == b'_' {
                        end += 1;
                    } else {
                        break;
                    }
                } else {
                    let Some(next) = s[end..].chars().next() else {
                        break;
                    };
                    if next.is_alphanumeric() {
                        end += next.len_utf8();
                    } else {
                        break;
                    }
                }
            }
        } else if ch.is_whitespace() {
            while end < bytes.len() {
                let next = bytes[end];
                if next.is_ascii() {
                    if matches!(next, b' ' | b'\t' | b'\x0b' | b'\x0c') {
                        end += 1;
                    } else {
                        break;
                    }
                } else {
                    let Some(next) = s[end..].chars().next() else {
                        break;
                    };
                    if next.is_whitespace() {
                        end += next.len_utf8();
                    } else {
                        break;
                    }
                }
            }
        }
        tokens.push(&s[start..end]);
        start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_tokens(s: &str) -> Vec<&str> {
        let mut tokens = Vec::new();
        let mut chars = s.char_indices().peekable();

        while let Some(&(start, ch)) = chars.peek() {
            if ch == '\r' {
                chars.next();
                let mut end = start + ch.len_utf8();
                if chars.peek().is_some_and(|&(_, c)| c == '\n') {
                    chars.next();
                    end += 1;
                }
                tokens.push(&s[start..end]);
            } else if ch.is_alphanumeric() || ch == '_' {
                let mut end = start + ch.len_utf8();
                chars.next();
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_alphanumeric() || c == '_' {
                        end += c.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(&s[start..end]);
            } else if ch.is_whitespace() {
                let mut end = start + ch.len_utf8();
                chars.next();
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_whitespace() && c != '\r' && c != '\n' {
                        end += c.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(&s[start..end]);
            } else {
                chars.next();
                tokens.push(&s[start..start + ch.len_utf8()]);
            }
        }
        tokens
    }

    #[test]
    fn scanner_matches_reference_for_every_ascii_character() {
        for byte in 0..=127_u8 {
            let ch = char::from(byte);
            for input in [
                format!("a{ch}b"),
                format!(" {ch} "),
                format!("\n{ch} \t"),
                format!("\r{ch}\n"),
                format!("\u{a0}{ch}\u{2003}"),
            ] {
                let expected = reference_tokens(&input);
                assert_eq!(tokenize_for_diff(&input), expected, "byte {byte}");
                assert_eq!(expected.concat(), input);
                let mut appended = vec!["prefix"];
                tokenize_for_diff_into(&input, &mut appended);
                assert_eq!(&appended[1..], expected);
                assert_eq!(appended[0], "prefix");
            }
        }
    }

    #[test]
    fn scanner_preserves_unicode_boundaries_and_newline_runs() {
        let cases = [
            ("a変数_٣①z", vec!["a変数_٣①z"]),
            ("a\u{301}b", vec!["a", "\u{301}", "b"]),
            ("a👩\u{200d}💻b", vec!["a", "👩", "\u{200d}", "💻", "b"]),
            ("\n \t\u{a0}x", vec!["\n \t\u{a0}", "x"]),
            ("\r\n \t", vec!["\r\n", " \t"]),
            (" \n ", vec![" ", "\n "]),
            ("\n\n ", vec!["\n", "\n "]),
            (" \u{b}\u{c}\t", vec![" \u{b}\u{c}\t"]),
            ("\u{200b}\u{feff}", vec!["\u{200b}", "\u{feff}"]),
        ];
        for (input, expected) in cases {
            assert_eq!(reference_tokens(input), expected);
            assert_eq!(tokenize_for_diff(input), expected);
        }
        for whitespace in [
            '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2028}', '\u{2029}', '\u{202f}',
            '\u{205f}', '\u{3000}',
        ] {
            for input in [
                format!("a \t{whitespace} \u{b}b"),
                format!("\n{whitespace}\t"),
                format!("{whitespace}\r\n{whitespace}"),
            ] {
                assert_eq!(tokenize_for_diff(&input), reference_tokens(&input));
            }
        }
        let input = format!(
            "{}変数_٣①z{}",
            "ascii_identifier_".repeat(128),
            "identifier_".repeat(128)
        );
        assert_eq!(tokenize_for_diff(&input), reference_tokens(&input));
    }

    #[test]
    fn appending_tokens_keeps_existing_tokens_and_crlf() {
        let mut tokens = vec!["prefix"];
        tokenize_for_diff_into("alpha\r\nbeta", &mut tokens);
        assert_eq!(tokens, vec!["prefix", "alpha", "\r\n", "beta"]);
    }

    #[test]
    fn test_identifiers() {
        assert_eq!(tokenize_for_diff("foo_bar"), vec!["foo_bar"]);
    }

    #[test]
    fn test_camel_case() {
        assert_eq!(tokenize_for_diff("fooBar"), vec!["fooBar"]);
    }

    #[test]
    fn test_operator_expression() {
        assert_eq!(tokenize_for_diff("x + y"), vec!["x", " ", "+", " ", "y"]);
    }

    #[test]
    fn test_punctuation_split() {
        assert_eq!(tokenize_for_diff("a.b()"), vec!["a", ".", "b", "(", ")"]);
    }

    #[test]
    fn test_whitespace_run() {
        assert_eq!(tokenize_for_diff("a  b"), vec!["a", "  ", "b"]);
    }

    #[test]
    fn test_unicode_identifier() {
        assert_eq!(
            tokenize_for_diff("変数 + 1"),
            vec!["変数", " ", "+", " ", "1"]
        );
    }

    #[test]
    fn test_empty() {
        let result: Vec<&str> = Vec::new();
        assert_eq!(tokenize_for_diff(""), result);
    }

    #[test]
    fn test_crlf() {
        assert_eq!(tokenize_for_diff("a\r\nb"), vec!["a", "\r\n", "b"]);
    }

    #[test]
    fn test_lone_cr_at_end() {
        assert_eq!(tokenize_for_diff("a\r"), vec!["a", "\r"]);
    }

    #[test]
    fn test_lone_cr_mid() {
        assert_eq!(tokenize_for_diff("a\rb"), vec!["a", "\r", "b"]);
    }
}
