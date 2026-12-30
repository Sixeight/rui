use crate::source::{SourceSymbolUsage, SymbolUsageRole};

use super::lang::{Lang, is_keyword};
use super::parser::{is_ident_continue, is_ident_start, leading_identifier};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenKind {
    Ident,
    Punct,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CodeToken<'a> {
    kind: TokenKind,
    text: &'a str,
    paren_depth: usize,
    bracket_depth: usize,
    brace_depth: usize,
}

#[derive(Default)]
pub(super) struct HunkLexState {
    block_comment_depth: usize,
    py_triple_quote: Option<u8>,
}

impl HunkLexState {
    pub(super) fn for_hunk(lang: Lang, lines: &[&str]) -> Self {
        let block_comment_depth = if hunk_starts_in_block_comment(lang, lines) {
            1
        } else {
            0
        };
        Self {
            block_comment_depth,
            py_triple_quote: None,
        }
    }
}

pub(super) fn hunk_starts_in_block_comment(lang: Lang, lines: &[&str]) -> bool {
    if lang == Lang::Python {
        return false;
    }
    for line in lines {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_double = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_double {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_double = false;
                }
                i += 1;
                continue;
            }
            if b == b'"' {
                in_double = true;
                i += 1;
                continue;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                break;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                return false;
            }
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                return true;
            }
            i += 1;
        }
    }
    false
}

fn is_rust_ignored_attribute_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed
        .strip_prefix("#![")
        .or_else(|| trimmed.strip_prefix("#["))
    else {
        return false;
    };
    let Some(attr_name) = leading_identifier(rest) else {
        return false;
    };
    matches!(
        attr_name,
        "cfg"
            | "cfg_attr"
            | "allow"
            | "warn"
            | "deny"
            | "forbid"
            | "expect"
            | "test"
            | "inline"
            | "must_use"
            | "deprecated"
            | "doc"
            | "repr"
            | "non_exhaustive"
            | "automatically_derived"
            | "cold"
            | "track_caller"
            | "no_mangle"
            | "export_name"
            | "link_name"
            | "should_panic"
            | "ignore"
            | "bench"
            | "serde"
    )
}

pub(super) fn lex_code_tokens<'a>(
    lang: Lang,
    line: &'a str,
    state: &mut HunkLexState,
) -> Vec<CodeToken<'a>> {
    if lang == Lang::Rust
        && state.block_comment_depth == 0
        && is_rust_ignored_attribute_line(line.trim())
    {
        return Vec::new();
    }
    let mut tokens = Vec::new();
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    lex_code_slice(
        lang,
        line,
        state,
        &mut tokens,
        &mut paren_depth,
        &mut bracket_depth,
        &mut brace_depth,
    );
    tokens
}

fn lex_code_slice<'a>(
    lang: Lang,
    line: &'a str,
    state: &mut HunkLexState,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let nested_block_comments = matches!(lang, Lang::Rust | Lang::Swift | Lang::Kotlin);

    while i < bytes.len() {
        // Inside multi-line block comment
        if state.block_comment_depth > 0 {
            if nested_block_comments && bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                state.block_comment_depth += 1;
                i += 2;
            } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                state.block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        // Inside Python multi-line triple-quoted string
        if let Some(quote) = state.py_triple_quote {
            if bytes[i] == b'\\' {
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == quote
                && bytes.get(i + 1) == Some(&quote)
                && bytes.get(i + 2) == Some(&quote)
            {
                state.py_triple_quote = None;
                i += 3;
                continue;
            }
            i += 1;
            continue;
        }

        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comments
        if lang == Lang::Python && b == b'#' {
            break;
        }
        if lang != Lang::Python && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            break;
        }

        // Block comment start
        if lang != Lang::Python && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            state.block_comment_depth = 1;
            i += 2;
            continue;
        }

        // Rust raw/byte/c string literals: r"...", r#"..."#, b"...", br#"..."#, c"...", cr#"..."#
        if lang == Lang::Rust
            && let Some(next_idx) = try_skip_rust_prefixed_string(bytes, i)
        {
            i = next_idx;
            continue;
        }

        // Python prefixed string literals: f"...", r"...", b"...", u"...", fr"""...""", etc.
        if lang == Lang::Python
            && let Some(next_idx) = try_lex_python_prefixed_string(
                line,
                i,
                state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            )
        {
            i = next_idx;
            continue;
        }

        // Double-quoted strings (including Swift/Kotlin interpolation and Python triple quotes)
        if b == b'"' {
            if lang == Lang::Python
                && bytes.get(i + 1) == Some(&b'"')
                && bytes.get(i + 2) == Some(&b'"')
            {
                state.py_triple_quote = Some(b'"');
                i += 3;
                continue;
            }
            i = lex_double_quoted_string(
                lang,
                line,
                i,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            continue;
        }

        // Single-quoted strings, char literals, and Rust lifetimes/labels
        if b == b'\'' {
            if lang == Lang::Python
                && bytes.get(i + 1) == Some(&b'\'')
                && bytes.get(i + 2) == Some(&b'\'')
            {
                state.py_triple_quote = Some(b'\'');
                i += 3;
                continue;
            }
            i = skip_single_quote(lang, bytes, i);
            continue;
        }

        // Backtick strings: Go raw strings, TS/JS template literals
        if b == b'`' {
            if lang == Lang::Go {
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                continue;
            }
            if lang == Lang::TsJs {
                i = lex_ts_template_string(
                    line,
                    i,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
                continue;
            }
        }

        // Numeric literals (skip `0xff`, `0b101`, `10usize`, `3.14e-2f64`, etc.)
        if b.is_ascii_digit() {
            i = skip_numeric_literal(bytes, i);
            continue;
        }

        // Identifier
        if is_ident_start(b as char) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_continue(bytes[i] as char) {
                i += 1;
            }
            tokens.push(CodeToken {
                kind: TokenKind::Ident,
                text: &line[start..i],
                paren_depth: *paren_depth,
                bracket_depth: *bracket_depth,
                brace_depth: *brace_depth,
            });
            continue;
        }

        // Multi-char punctuation
        if let Some(len) = multi_char_punct_len(bytes, i) {
            tokens.push(CodeToken {
                kind: TokenKind::Punct,
                text: &line[i..i + len],
                paren_depth: *paren_depth,
                bracket_depth: *bracket_depth,
                brace_depth: *brace_depth,
            });
            i += len;
            continue;
        }

        // Single-char punctuation (advance by full UTF-8 char if non-ASCII)
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        match b {
            b'(' => *paren_depth += 1,
            b')' => *paren_depth = paren_depth.saturating_sub(1),
            b'[' => *bracket_depth += 1,
            b']' => *bracket_depth = bracket_depth.saturating_sub(1),
            b'{' => *brace_depth += 1,
            b'}' => *brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        tokens.push(CodeToken {
            kind: TokenKind::Punct,
            text: &line[i..i + ch_len],
            paren_depth: *paren_depth,
            bracket_depth: *bracket_depth,
            brace_depth: *brace_depth,
        });
        i += ch_len;
    }
}

fn multi_char_punct_len(bytes: &[u8], i: usize) -> Option<usize> {
    let b0 = bytes[i];
    let b1 = *bytes.get(i + 1)?;
    if b0 == b'.' && b1 == b'.' {
        return Some(if bytes.get(i + 2) == Some(&b'.') {
            3
        } else {
            2
        });
    }
    match (b0, b1) {
        (b':', b':')
        | (b'?', b'.')
        | (b'-', b'>')
        | (b'=', b'>')
        | (b':', b'=')
        | (b'=', b'=')
        | (b'!', b'=')
        | (b'<', b'=')
        | (b'>', b'=') => Some(2),
        _ => None,
    }
}

fn skip_numeric_literal(bytes: &[u8], mut i: usize) -> usize {
    if bytes[i] == b'0'
        && matches!(
            bytes.get(i + 1),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    // Optional fractional digits (not `.method()` or `..`)
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    // Optional exponent `e+10` / `E-2`
    if matches!(bytes.get(i), Some(b'e' | b'E'))
        && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
            || (matches!(bytes.get(i + 1), Some(b'+' | b'-'))
                && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
    {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    // Optional type suffix (`usize`, `u8`, `f64`, `i32`, `L`, `n`, ...)
    while i < bytes.len() && is_ident_continue(bytes[i] as char) {
        i += 1;
    }
    i
}

fn try_skip_rust_prefixed_string(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    let is_raw = match (bytes.get(j), bytes.get(j + 1)) {
        (Some(b'r'), Some(b'"' | b'#')) => {
            j += 1;
            true
        }
        (Some(b'b' | b'c'), Some(b'r')) if matches!(bytes.get(j + 2), Some(b'"' | b'#')) => {
            j += 2;
            true
        }
        (Some(b'b' | b'c'), Some(b'"')) => {
            j += 1;
            false
        }
        (Some(b'b'), Some(b'\'')) => {
            return Some(skip_single_quote(Lang::Rust, bytes, j + 1));
        }
        _ => return None,
    };

    if !is_raw {
        // Skip normal `"..."`
        j += 1;
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == b'"' {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }

    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut matched = 0;
            while matched < hashes && bytes.get(j + 1 + matched) == Some(&b'#') {
                matched += 1;
            }
            if matched == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(bytes.len())
}

fn try_lex_python_prefixed_string<'a>(
    line: &'a str,
    i: usize,
    state: &mut HunkLexState,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut j = i;
    let mut is_fstring = false;
    while j < bytes.len() && j - i < 2 {
        match bytes[j] {
            b'f' | b'F' => {
                is_fstring = true;
                j += 1;
            }
            b'r' | b'R' | b'b' | b'B' | b'u' | b'U' => {
                j += 1;
            }
            _ => break,
        }
    }
    if j == i {
        return None;
    }
    let quote = *bytes.get(j)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let is_triple = bytes.get(j + 1) == Some(&quote) && bytes.get(j + 2) == Some(&quote);
    if is_triple {
        state.py_triple_quote = Some(quote);
        return Some(j + 3);
    }
    j += 1;
    if !is_fstring {
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == quote {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }

    // Python f-string: skip literal text, lex `{expr}` interpolations.
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == quote {
            return Some(j + 1);
        }
        if bytes[j] == b'{' {
            if bytes.get(j + 1) == Some(&b'{') {
                j += 2;
                continue;
            }
            let expr_start = j + 1;
            j += 1;
            let mut depth = 1usize;
            let mut expr_end = None;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            if expr_end.is_none() {
                                expr_end = Some(j);
                            }
                            j += 1;
                            break;
                        }
                    }
                    b':' | b'!' if depth == 1 && expr_end.is_none() => {
                        expr_end = Some(j);
                    }
                    _ => {}
                }
                j += 1;
            }
            let end = expr_end.unwrap_or(j);
            if end > expr_start {
                let mut inner_state = HunkLexState::default();
                lex_code_slice(
                    Lang::Python,
                    &line[expr_start..end],
                    &mut inner_state,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
            }
            continue;
        }
        j += 1;
    }
    Some(bytes.len())
}

fn lex_double_quoted_string<'a>(
    lang: Lang,
    line: &'a str,
    start: usize,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> usize {
    let bytes = line.as_bytes();
    let mut j = start + 1;
    while j < bytes.len() {
        if lang == Lang::Swift && bytes[j] == b'\\' && bytes.get(j + 1) == Some(&b'(') {
            let expr_start = j + 2;
            j += 2;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let mut inner_state = HunkLexState::default();
            lex_code_slice(
                lang,
                &line[expr_start..j],
                &mut inner_state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            j = (j + 1).min(bytes.len());
            continue;
        }
        if lang == Lang::Kotlin && bytes[j] == b'$' {
            if bytes.get(j + 1) == Some(&b'{') {
                let expr_start = j + 2;
                j += 2;
                let mut depth = 1usize;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let mut inner_state = HunkLexState::default();
                lex_code_slice(
                    lang,
                    &line[expr_start..j],
                    &mut inner_state,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
                j = (j + 1).min(bytes.len());
                continue;
            } else if bytes.get(j + 1).is_some_and(|&c| is_ident_start(c as char)) {
                let id_start = j + 1;
                j += 2;
                while j < bytes.len() && is_ident_continue(bytes[j] as char) {
                    j += 1;
                }
                tokens.push(CodeToken {
                    kind: TokenKind::Ident,
                    text: &line[id_start..j],
                    paren_depth: *paren_depth,
                    bracket_depth: *bracket_depth,
                    brace_depth: *brace_depth,
                });
                continue;
            }
        }
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'"' {
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

fn lex_ts_template_string<'a>(
    line: &'a str,
    start: usize,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> usize {
    let bytes = line.as_bytes();
    let mut j = start + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'`' {
            return j + 1;
        }
        if bytes[j] == b'$' && bytes.get(j + 1) == Some(&b'{') {
            let expr_start = j + 2;
            j += 2;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let mut inner_state = HunkLexState::default();
            lex_code_slice(
                Lang::TsJs,
                &line[expr_start..j],
                &mut inner_state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            j = (j + 1).min(bytes.len());
            continue;
        }
        j += 1;
    }
    bytes.len()
}

fn skip_single_quote(lang: Lang, bytes: &[u8], start: usize) -> usize {
    match lang {
        Lang::Rust => {
            // Char literal: `'\n'`, `'\u{1234}'`, `'a'`
            if bytes.get(start + 1) == Some(&b'\\') {
                let mut j = start + 2;
                while j < bytes.len() && bytes[j] != b'\'' {
                    j += 1;
                }
                return (j + 1).min(bytes.len());
            }
            if bytes.get(start + 2) == Some(&b'\'') {
                return start + 3;
            }
            // Lifetime or loop label: `'a`, `'static`, `'ctx`
            let mut j = start + 1;
            while j < bytes.len() && is_ident_continue(bytes[j] as char) {
                j += 1;
            }
            j
        }
        Lang::TsJs | Lang::Python | Lang::Go | Lang::Kotlin => {
            let mut j = start + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j = (j + 2).min(bytes.len());
                    continue;
                }
                if bytes[j] == b'\'' {
                    return j + 1;
                }
                j += 1;
            }
            bytes.len()
        }
        Lang::Swift => start + 1,
    }
}

pub(super) fn usages_from_tokens(
    lang: Lang,
    line_no: u64,
    tokens: &[CodeToken<'_>],
    enclosing_owner: Option<&str>,
    line_def_name: Option<&str>,
) -> Vec<SourceSymbolUsage> {
    let mut out = Vec::new();
    let is_import_line = tokens
        .first()
        .is_some_and(|t| t.kind == TokenKind::Ident && matches!(t.text, "use" | "import" | "from"))
        || (tokens.first().is_some_and(|t| t.text == "pub")
            && tokens.get(1).is_some_and(|t| t.text == "use"));

    for (i, tok) in tokens.iter().enumerate() {
        if tok.kind != TokenKind::Ident {
            continue;
        }
        if tok.text.len() < 2 || is_keyword(lang, tok.text) {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| tokens.get(j));
        let next = tokens.get(i + 1);
        let is_declared_here = line_def_name == Some(tok.text);

        if !is_declared_here && is_non_reference_position(lang, tokens, i, is_import_line) {
            continue;
        }

        let is_call = token_is_call(lang, tokens, i);
        let (role, qualifier) = match prev {
            Some(p) if p.kind == TokenKind::Punct && p.text == "::" => (
                SymbolUsageRole::PathQualified { is_call },
                qualifier_before_path_sep(tokens, i - 1),
            ),
            Some(p) if p.kind == TokenKind::Punct && matches!(p.text, "." | "?.") => {
                let qualifier = i
                    .checked_sub(2)
                    .and_then(|j| tokens.get(j))
                    .filter(|t| t.kind == TokenKind::Ident)
                    .map(|t| t.text.to_string());
                (SymbolUsageRole::Member { is_call }, qualifier)
            }
            _ => (SymbolUsageRole::Bare { is_call }, None),
        };

        let _ = next;
        out.push(SourceSymbolUsage {
            line: line_no,
            name: tok.text.to_string(),
            role,
            qualifier,
            enclosing_owner: enclosing_owner.map(str::to_string),
            is_locally_bound: false,
            is_type_position: false,
        });
    }

    out
}

fn is_non_reference_position(
    lang: Lang,
    tokens: &[CodeToken<'_>],
    i: usize,
    is_import_line: bool,
) -> bool {
    let tok = &tokens[i];
    let prev = i.checked_sub(1).and_then(|j| tokens.get(j));
    let prev2 = i.checked_sub(2).and_then(|j| tokens.get(j));
    let next = tokens.get(i + 1);
    let next2 = tokens.get(i + 2);

    // Import alias: `use foo::bar as alias`, `import { a as b }`
    if is_import_line && prev.is_some_and(|p| p.kind == TokenKind::Ident && p.text == "as") {
        return true;
    }

    match lang {
        Lang::Rust => {
            // Struct field label / param name / `let name: T` (single `:`, not `::`)
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.kind == TokenKind::Ident && p.text == "where")
            {
                return true;
            }
            // Local variable binding: `let [mut|ref] name [= | : | ;]`
            let preceded_by_let = prev.is_some_and(|p| p.text == "let")
                || (prev.is_some_and(|p| matches!(p.text, "mut" | "ref"))
                    && prev2.is_some_and(|p| matches!(p.text, "let" | "ref")));
            if preceded_by_let
                && next.is_some_and(|n| {
                    n.kind == TokenKind::Punct && matches!(n.text, "=" | ":" | ";")
                })
            {
                return true;
            }
            // Loop variable binding: `for name in ...`
            if prev.is_some_and(|p| p.text == "for")
                && next.is_some_and(|n| n.kind == TokenKind::Ident && n.text == "in")
            {
                return true;
            }
            false
        }
        Lang::TsJs => {
            // Object literal key / interface property / param type: `name:` or `name?:`
            let followed_by_colon = next
                .is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                || (next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "?")
                    && next2.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":"));
            if followed_by_colon && !prev.is_some_and(|p| p.text == "?" || p.text == "case") {
                return true;
            }
            // Local variable declaration: `const/let/var name = ...`
            if prev.is_some_and(|p| matches!(p.text, "const" | "let" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":" | ";" | "of" | "in"))
            {
                return true;
            }
            false
        }
        Lang::Python => {
            // Keyword argument: `foo(target=1)`
            if tok.paren_depth > 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=")
            {
                return true;
            }
            // Parameter / variable annotation (not slice `a[x:y]` or dict `{k: v}`)
            if tok.bracket_depth == 0
                && tok.brace_depth == 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            // Top-of-statement assignment: `target = expr`
            if i == 0 && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=") {
                return true;
            }
            false
        }
        Lang::Go => {
            // Struct literal field key `Foo{Target: x}` or label (not `case Target:`)
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            // Short variable declaration `target := expr`
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":=") {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "var" | "const")) {
                return true;
            }
            false
        }
        Lang::Swift => {
            // Argument label / param / var annotation: `foo(target: 1)`
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "?" || p.text == "case")
            {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "let" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":"))
            {
                return true;
            }
            false
        }
        Lang::Kotlin => {
            // Named argument: `foo(target = 1)`
            if tok.paren_depth > 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=")
            {
                return true;
            }
            // Param / property type annotation
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "val" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":"))
            {
                return true;
            }
            false
        }
    }
}

fn token_is_call(lang: Lang, tokens: &[CodeToken<'_>], i: usize) -> bool {
    let Some(next) = tokens.get(i + 1) else {
        return false;
    };
    if next.kind == TokenKind::Punct && next.text == "(" {
        return true;
    }
    if lang == Lang::Rust && next.kind == TokenKind::Punct && next.text == "!" {
        return true;
    }
    // Rust turbofish call: `foo::<T>(...)`
    if lang == Lang::Rust
        && next.kind == TokenKind::Punct
        && next.text == "::"
        && tokens
            .get(i + 2)
            .is_some_and(|t| t.kind == TokenKind::Punct && t.text == "<")
    {
        return angle_group_followed_by_paren(tokens, i + 2);
    }
    // TS/Swift/Kotlin generic call: `foo<T>(...)`
    if matches!(lang, Lang::TsJs | Lang::Swift | Lang::Kotlin)
        && next.kind == TokenKind::Punct
        && next.text == "<"
    {
        return angle_group_followed_by_paren(tokens, i + 1);
    }
    false
}

fn angle_group_followed_by_paren(tokens: &[CodeToken<'_>], start: usize) -> bool {
    let mut depth = 0usize;
    let mut j = start;
    while j < tokens.len() {
        let t = tokens[j];
        if t.kind == TokenKind::Punct {
            if t.text == "<" {
                depth += 1;
            } else if t.text == ">" {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return tokens
                        .get(j + 1)
                        .is_some_and(|n| n.kind == TokenKind::Punct && n.text == "(");
                }
            }
        }
        j += 1;
    }
    false
}

fn qualifier_before_path_sep(tokens: &[CodeToken<'_>], sep_idx: usize) -> Option<String> {
    let mut j = sep_idx.checked_sub(1)?;
    // Skip turbofish `Vec::<T>::from`
    if tokens[j].kind == TokenKind::Punct && tokens[j].text == ">" {
        let mut depth = 1usize;
        while j > 0 && depth > 0 {
            j -= 1;
            if tokens[j].kind == TokenKind::Punct {
                if tokens[j].text == ">" {
                    depth += 1;
                } else if tokens[j].text == "<" {
                    depth -= 1;
                }
            }
        }
        // Step over `::` before `<` if present
        j = j.checked_sub(1)?;
        if tokens[j].kind == TokenKind::Punct && tokens[j].text == "::" {
            j = j.checked_sub(1)?;
        }
    }
    (tokens[j].kind == TokenKind::Ident).then(|| tokens[j].text.to_string())
}
