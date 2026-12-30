use crate::source::{SourceSymbolDef, SymbolDefScope};

use super::lang::{Lang, definition_keywords, is_keyword, is_modifier, lang_for_path};
use super::lexer::{HunkLexState, lex_code_tokens, usages_from_tokens};

/// Split off the leading whitespace-delimited token.
fn split_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..end], &s[end..]))
}

pub(super) fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub(super) fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Take the identifier at the very start of `s`, ignoring leading whitespace.
pub(super) fn leading_identifier(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let mut chars = s.char_indices();
    let (_, first) = chars.next()?;
    if !is_ident_start(first) {
        return None;
    }
    let end = chars
        .find(|(_, c)| !is_ident_continue(*c))
        .map_or(s.len(), |(i, _)| i);
    Some(&s[..end])
}

/// Skip a balanced `(...)` group at the start of `s`. Used for Go receivers.
pub(super) fn skip_paren_group(s: &str) -> Option<&str> {
    let s = s.trim_start();
    if !s.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[idx + 1..]);
                }
            }
            _ => {}
        }
    }
    None
}

/// If `line` declares a named symbol, return its kind keyword and name.
///
/// The kind is the source keyword itself (`fn`, `func`, `class`, ...) so the
/// popup can show what the reader would have typed.
///
/// Indented local variable bindings (`const`/`let` in TS/JS without `export`/
/// `declare`, indented `var`/`const` in Go, bare indented `let`/`var`/`val` in
/// Swift/Kotlin) are skipped so local variables do not pollute symbol lookup.
pub fn definition_in_line(path: &str, line: &str) -> Option<(&'static str, String)> {
    let lang = lang_for_path(path)?;
    let is_unindented = line == line.trim_start();
    let mut rest = line;
    let mut modifiers: Vec<&str> = Vec::new();

    loop {
        let (token, after) = split_token(rest)?;
        if lang == Lang::Swift
            && token == "class"
            && split_token(after).is_some_and(|(next, _)| next == "func")
        {
            // `class func` declares a method; `class Foo` declares a type.
            modifiers.push(token);
            rest = after;
            continue;
        }
        if let Some(keyword) = definition_keywords(lang)
            .iter()
            .find(|keyword| **keyword == token)
        {
            if is_indented_local_binding(lang, keyword, is_unindented, &modifiers) {
                return None;
            }
            let name = definition_name(lang, keyword, after)?;
            return Some((keyword, name));
        }
        if !is_modifier(lang, token) {
            return ts_method_in_line(lang, rest);
        }
        modifiers.push(token);
        rest = after;
    }
}

fn is_indented_local_binding(
    lang: Lang,
    keyword: &str,
    is_unindented: bool,
    modifiers: &[&str],
) -> bool {
    if is_unindented {
        return false;
    }
    match lang {
        Lang::TsJs => {
            matches!(keyword, "const" | "let")
                && !modifiers.iter().any(|m| matches!(*m, "export" | "declare"))
        }
        Lang::Go => matches!(keyword, "const" | "var"),
        Lang::Swift => matches!(keyword, "let" | "var") && modifiers.is_empty(),
        Lang::Kotlin => matches!(keyword, "val" | "var") && modifiers.is_empty(),
        Lang::Rust | Lang::Python => false,
    }
}

/// TypeScript/JavaScript class methods carry no keyword: `handleClick(e) {`.
///
/// Requiring the paren to touch the name and the line to end in `{` keeps
/// call sites (`foo(x);`) and control flow (`if (x) {`) out.
fn ts_method_in_line(lang: Lang, rest: &str) -> Option<(&'static str, String)> {
    if lang != Lang::TsJs || !rest.trim_end().ends_with('{') {
        return None;
    }
    let trimmed = rest.trim_start();
    let name = leading_identifier(trimmed)?;
    if is_keyword(lang, name) || !trimmed[name.len()..].starts_with('(') {
        return None;
    }
    Some(("method", name.to_string()))
}

fn definition_name(lang: Lang, keyword: &str, after: &str) -> Option<String> {
    // Go methods carry a receiver between the keyword and the name.
    let after = if lang == Lang::Go && keyword == "func" {
        skip_paren_group(after).unwrap_or(after)
    } else {
        after
    };
    leading_identifier(after).map(str::to_string)
}

/// Identifiers on `line`, in order, deduplicated, with keywords, comments,
/// strings, lifetimes, numeric literals, field labels, named arguments, and
/// local bindings removed for supported languages.
///
/// Single-character names are dropped: they are generics and loop variables
/// far more often than something worth jumping to.
pub fn identifiers_in_line(path: &str, line: &str) -> Vec<String> {
    let Some(lang) = lang_for_path(path) else {
        return raw_identifiers_in_line(line);
    };
    let mut state = HunkLexState::default();
    let tokens = lex_code_tokens(lang, line, &mut state);
    let def_name = definition_in_line(path, line).map(|(_, name)| name);
    let mut out: Vec<String> = Vec::new();
    for usage in usages_from_tokens(lang, 0, &tokens, None, def_name.as_deref()) {
        if !out.iter().any(|seen| seen == &usage.name) {
            out.push(usage.name);
        }
    }
    out
}

pub(super) fn raw_identifiers_in_line(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = 0;

    while idx < bytes.len() {
        let c = bytes[idx] as char;
        if !is_ident_start(c) {
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < bytes.len() && is_ident_continue(bytes[idx] as char) {
            idx += 1;
        }
        let token = &line[start..idx];
        if token.len() < 2 {
            continue;
        }
        if !out.iter().any(|seen| seen == token) {
            out.push(token.to_string());
        }
    }

    out
}

#[derive(Debug, Clone)]
pub(super) struct OwnerFrame {
    pub(super) indent: usize,
    pub(super) owner: String,
    pub(super) trait_name: Option<String>,
    pub(super) is_trait: bool,
    pub(super) in_mod_tests: bool,
}

#[derive(Default)]
pub(super) struct OwnerStack {
    frames: Vec<OwnerFrame>,
}

impl OwnerStack {
    pub(super) fn current(&self) -> Option<&OwnerFrame> {
        self.frames.last()
    }

    pub(super) fn in_mod_tests(&self) -> bool {
        self.frames.iter().any(|f| f.in_mod_tests)
    }

    pub(super) fn pop_for_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let indent = leading_indent(line);
        while self.frames.last().is_some_and(|top| indent <= top.indent) {
            self.frames.pop();
        }
    }

    pub(super) fn maybe_push(&mut self, lang: Lang, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        // Single-line blocks like `impl Foo {}` close immediately.
        let opens_block = match lang {
            Lang::Python => trimmed.ends_with(':'),
            _ => {
                let open = trimmed.bytes().filter(|&b| b == b'{').count();
                let close = trimmed.bytes().filter(|&b| b == b'}').count();
                open > close
            }
        };
        if !opens_block {
            return;
        }
        let indent = leading_indent(line);
        if let Some(frame) = parse_owner_header(lang, trimmed, indent) {
            self.frames.push(frame);
        }
    }
}

pub(super) fn leading_indent(line: &str) -> usize {
    let mut cols = 0;
    for b in line.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4,
            _ => break,
        }
    }
    cols
}

pub(super) fn parse_owner_header(lang: Lang, trimmed: &str, indent: usize) -> Option<OwnerFrame> {
    match lang {
        Lang::Rust => {
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("impl")
                && rest
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || c == '<')
            {
                let (owner, trait_name) = parse_rust_impl_target(rest)?;
                return Some(OwnerFrame {
                    indent,
                    owner,
                    trait_name,
                    is_trait: false,
                    in_mod_tests: false,
                });
            }
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("trait")
                && rest.starts_with(char::is_whitespace)
                && let Some(name) = leading_identifier(rest)
            {
                return Some(OwnerFrame {
                    indent,
                    owner: name.to_string(),
                    trait_name: None,
                    is_trait: true,
                    in_mod_tests: false,
                });
            }
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("mod")
                && rest.starts_with(char::is_whitespace)
                && let Some(name) = leading_identifier(rest)
                && name == "tests"
            {
                return Some(OwnerFrame {
                    indent,
                    owner: String::new(),
                    trait_name: None,
                    is_trait: false,
                    in_mod_tests: true,
                });
            }
            None
        }
        Lang::TsJs => {
            let mut rest = trimmed;
            loop {
                let (tok, after) = split_token(rest)?;
                if tok == "class" {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: false,
                        in_mod_tests: false,
                    });
                }
                if tok == "interface" {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: true,
                        in_mod_tests: false,
                    });
                }
                if !is_modifier(lang, tok) {
                    return None;
                }
                rest = after;
            }
        }
        Lang::Python => {
            let rest = trimmed.strip_prefix("class")?;
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            let name = leading_identifier(rest)?;
            Some(OwnerFrame {
                indent,
                owner: name.to_string(),
                trait_name: None,
                is_trait: false,
                in_mod_tests: false,
            })
        }
        Lang::Swift | Lang::Kotlin => {
            let mut rest = trimmed;
            loop {
                let (tok, after) = split_token(rest)?;
                if matches!(
                    tok,
                    "class" | "struct" | "enum" | "actor" | "extension" | "object"
                ) {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: false,
                        in_mod_tests: false,
                    });
                }
                if matches!(tok, "protocol" | "interface") {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: true,
                        in_mod_tests: false,
                    });
                }
                if !is_modifier(lang, tok) {
                    return None;
                }
                rest = after;
            }
        }
        Lang::Go => None,
    }
}

fn strip_rust_modifiers(mut s: &str) -> &str {
    loop {
        let Some((tok, after)) = split_token(s) else {
            return s;
        };
        if is_modifier(Lang::Rust, tok) {
            s = after.trim_start();
        } else {
            return s.trim_start();
        }
    }
}

fn skip_angle_group(s: &str) -> &str {
    let s = s.trim_start();
    if !s.starts_with('<') {
        return s;
    }
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return &s[idx + 1..];
                }
            }
            _ => {}
        }
    }
    s
}

/// Parse `impl<T> Foo<T> {` -> `("Foo", None)` and
/// `impl<T> Trait<T> for crate::Foo<T> {` -> `("Foo", Some("Trait"))`.
fn parse_rust_impl_target(after_impl: &str) -> Option<(String, Option<String>)> {
    let mut s = skip_angle_group(after_impl).trim_start();
    if let Some(before_brace) = s.split('{').next() {
        s = before_brace.trim();
    }
    if let Some(before_where) = s.split(" where ").next() {
        s = before_where.trim();
    }
    if let Some((trait_part, type_part)) = split_top_level_for(s) {
        let owner = extract_base_type_ident(type_part)?;
        let trait_name = extract_base_type_ident(trait_part);
        Some((owner, trait_name))
    } else {
        let owner = extract_base_type_ident(s)?;
        Some((owner, None))
    }
}

fn split_top_level_for(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'<' => angle += 1,
            b'>' => angle = angle.saturating_sub(1),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'f' if angle == 0 && paren == 0 => {
                let prev_ws = i > 0 && bytes[i - 1].is_ascii_whitespace();
                let next_ws = i + 3 < bytes.len() && bytes[i + 3].is_ascii_whitespace();
                if prev_ws && next_ws && s[i..].starts_with("for") {
                    return Some((s[..i].trim(), s[i + 3..].trim()));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn extract_base_type_ident(mut s: &str) -> Option<String> {
    s = s.trim();
    while let Some(rest) = s
        .strip_prefix('&')
        .or_else(|| s.strip_prefix("mut "))
        .or_else(|| s.strip_prefix("dyn "))
        .or_else(|| s.strip_prefix('*'))
    {
        s = rest.trim_start();
    }
    // Strip Rust lifetime after `&`, e.g. `&'a Foo`
    if s.starts_with('\'')
        && let Some((_, after)) = split_token(s)
    {
        s = after.trim_start();
        if let Some(after_mut) = s.strip_prefix("mut ") {
            s = after_mut.trim_start();
        }
    }
    // Stop at generic `<` or `[`
    let before_generics = s.split(['<', '[', '(']).next().unwrap_or(s).trim();
    // Take final `::` or `.` segment
    let last_seg = before_generics
        .rsplit("::")
        .next()
        .unwrap_or(before_generics)
        .rsplit('.')
        .next()
        .unwrap_or(before_generics)
        .trim();
    leading_identifier(last_seg).map(str::to_string)
}

pub(super) fn fallback_definition_info(
    path: &str,
    line_no: u64,
    line: &str,
    kind: &'static str,
    name: &str,
    enclosing: Option<&OwnerFrame>,
    follow_up_lines: &[&str],
) -> SourceSymbolDef {
    let lang = lang_for_path(path);
    let trimmed = line.trim();
    let is_unindented = line == line.trim_start();
    let owner = enclosing
        .filter(|e| !e.owner.is_empty())
        .map(|e| e.owner.clone());
    let trait_name = enclosing.and_then(|e| e.trait_name.clone());
    let owner_is_trait = enclosing.is_some_and(|e| e.is_trait);
    let in_mod_tests = enclosing.is_some_and(|e| e.in_mod_tests);

    let mut def = SourceSymbolDef {
        line: line_no,
        kind,
        name: name.to_string(),
        scope: SymbolDefScope::TopLevel,
        owner,
        trait_name,
        owner_is_trait,
        is_file_private: in_mod_tests,
    };

    match lang {
        Some(Lang::Rust) => {
            if kind == "fn" {
                let takes_self = rust_fn_takes_self(line, follow_up_lines);
                if takes_self {
                    def.scope = SymbolDefScope::Method;
                } else if def.owner.is_some()
                    || (!is_unindented
                        && (trimmed.starts_with("pub")
                            || trimmed.contains("-> Self")
                            || trimmed.contains("Option<Self>")
                            || trimmed.contains("Result<Self")))
                {
                    def.scope = SymbolDefScope::Associated;
                }
            } else if matches!(kind, "const" | "type") && def.owner.is_some() {
                def.scope = SymbolDefScope::Associated;
            }
        }
        Some(Lang::Go) => {
            if kind == "func"
                && let Some(after_func) = trimmed.strip_prefix("func").map(str::trim_start)
                && after_func.starts_with('(')
            {
                def.scope = SymbolDefScope::Method;
                def.owner = parse_go_receiver_type(after_func);
            }
        }
        Some(Lang::TsJs) => {
            if kind == "method" {
                if has_modifier_token(trimmed, "static") {
                    def.scope = SymbolDefScope::Associated;
                } else {
                    def.scope = SymbolDefScope::Method;
                }
                if has_modifier_token(trimmed, "private") {
                    def.is_file_private = true;
                }
            }
        }
        Some(Lang::Python) => {
            if kind == "def" && python_def_takes_self(line, follow_up_lines) {
                def.scope = SymbolDefScope::Method;
            }
        }
        Some(Lang::Swift) => {
            if has_modifier_token(trimmed, "private") || has_modifier_token(trimmed, "fileprivate")
            {
                def.is_file_private = true;
            }
            if kind == "func" {
                if has_modifier_token(trimmed, "static") || trimmed.contains("class func ") {
                    def.scope = SymbolDefScope::Associated;
                } else if !is_unindented || def.owner.is_some() {
                    def.scope = SymbolDefScope::Method;
                }
            }
        }
        Some(Lang::Kotlin) => {
            if has_modifier_token(trimmed, "private") {
                def.is_file_private = true;
            }
            if kind == "fun" && (!is_unindented || def.owner.is_some()) {
                def.scope = SymbolDefScope::Method;
            }
        }
        None => {}
    }

    def
}

fn has_modifier_token(trimmed: &str, target: &str) -> bool {
    trimmed.split_whitespace().take(5).any(|tok| tok == target)
}

fn rust_fn_takes_self(line: &str, follow_up_lines: &[&str]) -> bool {
    let Some(open) = line.find('(') else {
        return false;
    };
    let rest = line[open + 1..].trim_start();
    if !rest.is_empty() && !rest.starts_with("//") {
        return starts_with_rust_self_param(rest);
    }
    for next in follow_up_lines {
        let t = next.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if t.starts_with(')') {
            return false;
        }
        return starts_with_rust_self_param(t);
    }
    false
}

fn starts_with_rust_self_param(s: &str) -> bool {
    let mut s = s.trim_start();
    if let Some(rest) = s.strip_prefix('&') {
        s = rest.trim_start();
        if s.starts_with('\'')
            && let Some((_, after)) = split_token(s)
        {
            s = after.trim_start();
        }
    }
    if let Some(rest) = s.strip_prefix("mut")
        && rest.starts_with(char::is_whitespace)
    {
        s = rest.trim_start();
    }
    if let Some(rest) = s.strip_prefix("self") {
        return rest.chars().next().is_none_or(|c| !is_ident_continue(c));
    }
    false
}

fn python_def_takes_self(line: &str, follow_up_lines: &[&str]) -> bool {
    let Some(open) = line.find('(') else {
        return false;
    };
    let rest = line[open + 1..].trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return leading_identifier(rest).is_some_and(|id| id == "self" || id == "cls");
    }
    for next in follow_up_lines {
        let t = next.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with(')') {
            return false;
        }
        return leading_identifier(t).is_some_and(|id| id == "self" || id == "cls");
    }
    false
}

fn parse_go_receiver_type(after_func: &str) -> Option<String> {
    let rest = after_func.strip_prefix('(')?;
    let close = rest.find(')')?;
    let inside = rest[..close].trim();
    // Receiver is either `s *Server`, `s Server`, or `*Server`
    let type_part = inside.split_whitespace().last()?;
    extract_base_type_ident(type_part)
}
