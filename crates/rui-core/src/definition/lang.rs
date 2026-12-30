/// Languages whose definition syntax we recognize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lang {
    Rust,
    Go,
    TsJs,
    Python,
    Swift,
    Kotlin,
}

pub(super) fn lang_for_path(path: &str) -> Option<Lang> {
    match path.rsplit('.').next()? {
        "rs" => Some(Lang::Rust),
        "go" => Some(Lang::Go),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(Lang::TsJs),
        "py" => Some(Lang::Python),
        "swift" => Some(Lang::Swift),
        "kt" | "kts" => Some(Lang::Kotlin),
        _ => None,
    }
}

/// Whether the file extension has a definition parser.
pub fn is_supported_path(path: &str) -> bool {
    lang_for_path(path).is_some()
}

/// Leading tokens that introduce a named definition.
pub(super) fn definition_keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => &[
            "fn",
            "struct",
            "enum",
            "trait",
            "type",
            "const",
            "static",
            "mod",
            "macro_rules!",
        ],
        Lang::Go => &["func", "type", "const", "var"],
        Lang::TsJs => &[
            "function",
            "class",
            "interface",
            "type",
            "enum",
            "const",
            "let",
        ],
        Lang::Python => &["def", "class"],
        Lang::Swift => &[
            "func",
            "class",
            "struct",
            "enum",
            "protocol",
            "typealias",
            "extension",
            "actor",
            "let",
            "var",
        ],
        Lang::Kotlin => &[
            "fun",
            "class",
            "object",
            "interface",
            "typealias",
            "val",
            "var",
        ],
    }
}

/// Tokens that may precede a definition keyword.
///
/// Checked only after the keyword table misses, so words appearing in both
/// tables (`static`, `const`, `type`) still resolve as definitions.
pub(super) fn is_modifier(lang: Lang, token: &str) -> bool {
    match lang {
        Lang::Rust => {
            matches!(token, "pub" | "async" | "unsafe" | "extern" | "default")
                || token.starts_with("pub(")
        }
        Lang::Go => false,
        Lang::TsJs => matches!(
            token,
            "export"
                | "default"
                | "declare"
                | "abstract"
                | "async"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "readonly"
        ),
        Lang::Python => token == "async",
        Lang::Swift => matches!(
            token,
            "public"
                | "private"
                | "fileprivate"
                | "internal"
                | "open"
                | "final"
                | "static"
                | "class"
                | "mutating"
                | "nonmutating"
                | "override"
                | "required"
                | "convenience"
                | "indirect"
                | "async"
                | "throws"
                | "rethrows"
                | "nonisolated"
        ),
        Lang::Kotlin => matches!(
            token,
            "public"
                | "private"
                | "protected"
                | "internal"
                | "open"
                | "final"
                | "abstract"
                | "sealed"
                | "data"
                | "value"
                | "inline"
                | "infix"
                | "operator"
                | "suspend"
                | "tailrec"
                | "external"
                | "expect"
                | "actual"
                | "companion"
                | "enum"
        ),
    }
}

/// Words that are never a symbol worth looking up.
pub(super) fn is_keyword(lang: Lang, token: &str) -> bool {
    const SHARED: &[&str] = &[
        "if", "else", "for", "while", "return", "break", "continue", "in", "true", "false", "null",
        "None", "self", "this", "new", "as", "and", "or", "not",
    ];
    if SHARED.contains(&token) {
        return true;
    }
    if definition_keywords(lang).contains(&token) || is_modifier(lang, token) {
        return true;
    }
    match lang {
        Lang::Rust => matches!(
            token,
            "let"
                | "mut"
                | "match"
                | "impl"
                | "where"
                | "use"
                | "crate"
                | "super"
                | "ref"
                | "dyn"
                | "move"
                | "loop"
                | "Self"
                | "await"
        ),
        Lang::Go => matches!(
            token,
            "package"
                | "import"
                | "range"
                | "defer"
                | "go"
                | "chan"
                | "map"
                | "switch"
                | "case"
                | "select"
                | "nil"
        ),
        Lang::TsJs => matches!(
            token,
            "var"
                | "await"
                | "typeof"
                | "instanceof"
                | "switch"
                | "case"
                | "throw"
                | "try"
                | "catch"
                | "finally"
                | "undefined"
                | "of"
                | "extends"
                | "implements"
                | "import"
                | "from"
        ),
        Lang::Python => matches!(
            token,
            "import"
                | "elif"
                | "try"
                | "except"
                | "finally"
                | "with"
                | "lambda"
                | "pass"
                | "raise"
                | "yield"
                | "global"
                | "nonlocal"
                | "is"
                | "True"
                | "False"
        ),
        Lang::Swift => matches!(
            token,
            "import"
                | "guard"
                | "switch"
                | "case"
                | "default"
                | "where"
                | "try"
                | "catch"
                | "throw"
                | "defer"
                | "init"
                | "deinit"
                | "get"
                | "set"
                | "willSet"
                | "didSet"
                | "some"
                | "any"
                | "associatedtype"
        ),
        Lang::Kotlin => matches!(
            token,
            "package"
                | "import"
                | "when"
                | "is"
                | "in"
                | "as"
                | "by"
                | "get"
                | "set"
                | "constructor"
                | "init"
                | "where"
        ),
    }
}
