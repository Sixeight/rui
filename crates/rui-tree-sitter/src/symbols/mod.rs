use std::collections::HashSet;

use rui_core::source::{FileSymbolAnalysis, SourceSymbolDef, SourceSymbolUsage, SymbolUsageRole};

#[cfg(feature = "go")]
mod go;
#[cfg(feature = "python")]
mod python;
#[cfg(feature = "rust")]
mod rust;
#[cfg(any(feature = "typescript", feature = "javascript"))]
mod ts_js;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TreeLang {
    #[cfg(feature = "rust")]
    Rust,
    #[cfg(any(feature = "typescript", feature = "javascript"))]
    TsJs,
    #[cfg(feature = "go")]
    Go,
    #[cfg(feature = "python")]
    Python,
}

#[derive(Debug, Clone)]
pub(super) struct OwnerContext {
    pub(super) owner: String,
    pub(super) trait_name: Option<String>,
    pub(super) is_trait: bool,
    pub(super) receiver_var: Option<String>,
}

pub(super) struct Extractor<'a> {
    pub(super) lang: TreeLang,
    pub(super) source: &'a [u8],
    pub(super) definitions: Vec<SourceSymbolDef>,
    pub(super) usages: Vec<SourceSymbolUsage>,
    pub(super) owners: Vec<OwnerContext>,
    pub(super) local_scopes: Vec<HashSet<String>>,
    pub(super) fn_depth: usize,
    pub(super) in_mod_tests: bool,
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
fn extract_with_lang(
    lang: TreeLang,
    root: tree_sitter::Node<'_>,
    source: &[u8],
) -> FileSymbolAnalysis {
    let mut extractor = Extractor {
        lang,
        source,
        definitions: Vec::new(),
        usages: Vec::new(),
        owners: Vec::new(),
        local_scopes: Vec::new(),
        fn_depth: 0,
        in_mod_tests: false,
    };
    extractor.visit(root);
    FileSymbolAnalysis {
        definitions: extractor.definitions,
        usages: extractor.usages,
    }
}

#[cfg(feature = "rust")]
pub(crate) fn rust_symbols(root: tree_sitter::Node<'_>, source: &[u8]) -> FileSymbolAnalysis {
    extract_with_lang(TreeLang::Rust, root, source)
}

#[cfg(any(feature = "typescript", feature = "javascript"))]
pub(crate) fn ts_js_symbols(root: tree_sitter::Node<'_>, source: &[u8]) -> FileSymbolAnalysis {
    extract_with_lang(TreeLang::TsJs, root, source)
}

#[cfg(feature = "go")]
pub(crate) fn go_symbols(root: tree_sitter::Node<'_>, source: &[u8]) -> FileSymbolAnalysis {
    extract_with_lang(TreeLang::Go, root, source)
}

#[cfg(feature = "python")]
pub(crate) fn python_symbols(root: tree_sitter::Node<'_>, source: &[u8]) -> FileSymbolAnalysis {
    extract_with_lang(TreeLang::Python, root, source)
}

#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
impl<'a> Extractor<'a> {
    pub(super) fn text(&self, node: tree_sitter::Node<'_>) -> Option<&'a str> {
        node.utf8_text(self.source).ok()
    }

    pub(super) fn line_of(node: tree_sitter::Node<'_>) -> u64 {
        node.start_position().row as u64 + 1
    }

    pub(super) fn current_owner(&self) -> Option<&OwnerContext> {
        self.owners.last()
    }

    pub(super) fn enclosing_owner_name(&self) -> Option<String> {
        self.current_owner().map(|o| o.owner.clone())
    }

    pub(super) fn is_locally_bound(&self, name: &str) -> bool {
        self.local_scopes.iter().any(|scope| scope.contains(name))
    }

    pub(super) fn bind_local(&mut self, name: &str) {
        if self.fn_depth > 0
            && name.len() >= 2
            && let Some(scope) = self.local_scopes.last_mut()
        {
            scope.insert(name.to_string());
        }
    }

    pub(super) fn push_usage(
        &mut self,
        node: tree_sitter::Node<'_>,
        name: &str,
        role: SymbolUsageRole,
        qualifier: Option<String>,
        is_type_position: bool,
    ) {
        if name.len() < 2 {
            return;
        }
        let is_locally_bound =
            matches!(role, SymbolUsageRole::Bare { .. }) && self.is_locally_bound(name);
        let enclosing_owner = match self.lang {
            #[cfg(feature = "go")]
            TreeLang::Go => self.current_owner().and_then(|o| {
                (o.receiver_var.is_some() && o.receiver_var == qualifier).then(|| o.owner.clone())
            }),
            _ => self.enclosing_owner_name(),
        };
        self.usages.push(SourceSymbolUsage {
            line: Self::line_of(node),
            name: name.to_string(),
            role,
            qualifier,
            enclosing_owner,
            is_locally_bound,
            is_type_position,
        });
    }

    pub(super) fn visit(&mut self, node: tree_sitter::Node<'_>) {
        match self.lang {
            #[cfg(feature = "rust")]
            TreeLang::Rust => self.visit_rust(node),
            #[cfg(any(feature = "typescript", feature = "javascript"))]
            TreeLang::TsJs => self.visit_ts_js(node),
            #[cfg(feature = "go")]
            TreeLang::Go => self.visit_go(node),
            #[cfg(feature = "python")]
            TreeLang::Python => self.visit_python(node),
        }
    }

    pub(super) fn visit_children(&mut self, node: tree_sitter::Node<'_>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit(child);
        }
    }
}
