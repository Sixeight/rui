use crate::LanguageRegistry;
#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
use crate::{LanguageConfig, ScopeRule};

pub(crate) fn register(_registry: &mut LanguageRegistry) {
    #[cfg(feature = "rust")]
    _registry.register(
        &["rs"],
        config(tree_sitter_rust::LANGUAGE.into(), "sample.rs"),
    );
    #[cfg(feature = "typescript")]
    _registry.register(
        &["ts", "tsx"],
        config(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "sample.ts",
        ),
    );
    #[cfg(feature = "javascript")]
    _registry.register(
        &["js", "jsx", "mjs", "cjs"],
        config(tree_sitter_javascript::LANGUAGE.into(), "sample.js"),
    );
    #[cfg(feature = "go")]
    _registry.register(
        &["go"],
        config(tree_sitter_go::LANGUAGE.into(), "sample.go"),
    );
    #[cfg(feature = "python")]
    _registry.register(
        &["py"],
        config(tree_sitter_python::LANGUAGE.into(), "sample.py"),
    );
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn config(language: tree_sitter::Language, path: &str) -> LanguageConfig {
    let mut config = LanguageConfig::new(language);
    config.scopes = scope_kinds_for_path(path)
        .iter()
        .map(|kind| {
            ScopeRule::new(
                kind,
                display_kind(kind),
                if *kind == "impl_item" {
                    &["name", "type"]
                } else {
                    &["name"]
                },
            )
        })
        .collect();
    config.control_kinds = control_kinds_for_path(path)
        .iter()
        .map(|kind| (*kind).to_owned())
        .collect();
    let ext = path.rsplit('.').next().unwrap_or("");
    config.imports = match ext {
        #[cfg(feature = "rust")]
        "rs" => crate::imports::rust_imports,
        #[cfg(any(feature = "typescript", feature = "javascript"))]
        "ts" | "js" => crate::imports::javascript_imports,
        #[cfg(feature = "go")]
        "go" => crate::imports::go_imports,
        #[cfg(feature = "python")]
        "py" => crate::imports::python_imports,
        _ => crate::empty_imports,
    };
    config.symbols = match ext {
        #[cfg(feature = "rust")]
        "rs" => Some(crate::symbols::rust_symbols),
        #[cfg(any(feature = "typescript", feature = "javascript"))]
        "ts" | "js" => Some(crate::symbols::ts_js_symbols),
        #[cfg(feature = "go")]
        "go" => Some(crate::symbols::go_symbols),
        #[cfg(feature = "python")]
        "py" => Some(crate::symbols::python_symbols),
        _ => None,
    };
    config
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
pub(crate) fn scope_kinds_for_path(path: &str) -> &'static [&'static str] {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => &[
            "mod_item",
            "impl_item",
            "function_item",
            "struct_item",
            "enum_item",
            "trait_item",
        ],
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => &[
            "class_declaration",
            "method_definition",
            "function_declaration",
            "generator_function_declaration",
            "interface_declaration",
            "module",
            "internal_module",
            "namespace_declaration",
        ],
        "go" => &[
            "type_declaration",
            "method_declaration",
            "function_declaration",
        ],
        "py" => &["class_definition", "function_definition"],
        _ => &[],
    }
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
pub(crate) fn control_kinds_for_path(path: &str) -> &'static [&'static str] {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => &[
            "if_expression",
            "else_clause",
            "match_expression",
            "match_arm",
            "for_expression",
            "while_expression",
            "loop_expression",
        ],
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => &[
            "if_statement",
            "else_clause",
            "switch_statement",
            "switch_case",
            "switch_default",
            "for_statement",
            "for_in_statement",
            "while_statement",
            "try_statement",
            "catch_clause",
        ],
        "go" => &[
            "if_statement",
            "expression_switch_statement",
            "type_switch_statement",
            "expression_case",
            "type_case",
            "default_case",
            "for_statement",
            "select_statement",
        ],
        "py" => &[
            "if_statement",
            "elif_clause",
            "else_clause",
            "match_statement",
            "case_clause",
            "for_statement",
            "while_statement",
            "try_statement",
            "except_clause",
            "with_statement",
        ],
        _ => &[],
    }
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn display_kind(kind: &str) -> &'static str {
    match kind {
        "mod_item" => "mod",
        "impl_item" => "impl",
        "function_item" | "function_declaration" | "function_definition" | "method_declaration" => {
            "fn"
        }
        "struct_item" => "struct",
        "enum_item" => "enum",
        "trait_item" => "trait",
        "class_declaration" | "class_definition" => "class",
        "method_definition" => "method",
        "type_declaration" => "type",
        _ => "",
    }
}
