use std::collections::HashSet;

use rui_core::source::{
    FileSymbolAnalysis, SourceSymbolDef, SourceSymbolUsage, SymbolDefScope, SymbolUsageRole,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeLang {
    Rust,
    TsJs,
    Go,
    Python,
}

#[derive(Debug, Clone)]
struct OwnerContext {
    owner: String,
    trait_name: Option<String>,
    is_trait: bool,
    receiver_var: Option<String>,
}

struct Extractor<'a> {
    lang: TreeLang,
    source: &'a [u8],
    definitions: Vec<SourceSymbolDef>,
    usages: Vec<SourceSymbolUsage>,
    owners: Vec<OwnerContext>,
    local_scopes: Vec<HashSet<String>>,
    fn_depth: usize,
    in_mod_tests: bool,
}

pub(crate) fn extract_file_symbols(
    path: &str,
    root: tree_sitter::Node<'_>,
    source: &[u8],
) -> Option<FileSymbolAnalysis> {
    let ext = path.rsplit('.').next()?;
    let lang = match ext {
        "rs" => TreeLang::Rust,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => TreeLang::TsJs,
        "go" => TreeLang::Go,
        "py" => TreeLang::Python,
        _ => return None,
    };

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
    Some(FileSymbolAnalysis {
        definitions: extractor.definitions,
        usages: extractor.usages,
    })
}

impl<'a> Extractor<'a> {
    fn text(&self, node: tree_sitter::Node<'_>) -> Option<&'a str> {
        node.utf8_text(self.source).ok()
    }

    fn line_of(node: tree_sitter::Node<'_>) -> u64 {
        node.start_position().row as u64 + 1
    }

    fn current_owner(&self) -> Option<&OwnerContext> {
        self.owners.last()
    }

    fn enclosing_owner_name(&self) -> Option<String> {
        self.current_owner().map(|o| o.owner.clone())
    }

    fn is_locally_bound(&self, name: &str) -> bool {
        self.local_scopes.iter().any(|scope| scope.contains(name))
    }

    fn bind_local(&mut self, name: &str) {
        if self.fn_depth > 0
            && name.len() >= 2
            && let Some(scope) = self.local_scopes.last_mut()
        {
            scope.insert(name.to_string());
        }
    }

    fn push_usage(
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

    fn visit(&mut self, node: tree_sitter::Node<'_>) {
        match self.lang {
            TreeLang::Rust => self.visit_rust(node),
            TreeLang::TsJs => self.visit_ts_js(node),
            TreeLang::Go => self.visit_go(node),
            TreeLang::Python => self.visit_python(node),
        }
    }

    fn visit_children(&mut self, node: tree_sitter::Node<'_>) {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit(child);
        }
    }

    // -----------------------------------------------------------------------
    // Rust
    // -----------------------------------------------------------------------

    fn visit_rust(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "line_comment" | "block_comment" | "string_literal" | "raw_string_literal"
            | "char_literal" | "integer_literal" | "float_literal" | "boolean_literal"
            | "lifetime" => return,

            "attribute_item" | "inner_attribute_item" => {
                self.visit_rust_attribute(node);
                return;
            }

            "impl_item" => {
                let owner = node
                    .child_by_field_name("type")
                    .and_then(|n| self.rust_base_type_name(n));
                let trait_name = node
                    .child_by_field_name("trait")
                    .and_then(|n| self.rust_base_type_name(n));
                // Visit type/trait/generics header outside the owner push
                if let Some(tp) = node.child_by_field_name("type_parameters") {
                    self.visit_rust(tp);
                }
                if let Some(tr) = node.child_by_field_name("trait") {
                    self.visit_rust(tr);
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_rust(ty);
                }
                if let Some(wc) = node.child_by_field_name("where_clause") {
                    self.visit_rust(wc);
                }
                let pushed = if let Some(owner) = owner {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name,
                        is_trait: false,
                        receiver_var: None,
                    });
                    true
                } else {
                    false
                };
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit_rust(body);
                }
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "trait_item" => {
                let name = node
                    .child_by_field_name("name")
                    .and_then(|n| self.text(n))
                    .map(str::to_string);
                if let Some(ref name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "trait",
                        name: name.clone(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.in_mod_tests || self.fn_depth > 0,
                    });
                }
                let pushed = if let Some(owner) = name {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name: None,
                        is_trait: true,
                        receiver_var: None,
                    });
                    true
                } else {
                    false
                };
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if node.child_by_field_name("name") == Some(child) {
                        continue;
                    }
                    self.visit_rust(child);
                }
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "mod_item" => {
                let name = node
                    .child_by_field_name("name")
                    .and_then(|n| self.text(n))
                    .map(str::to_string);
                let prev_tests = self.in_mod_tests;
                if let Some(ref name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "mod",
                        name: name.clone(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.in_mod_tests || self.fn_depth > 0,
                    });
                    if name == "tests" {
                        self.in_mod_tests = true;
                    }
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit_rust(body);
                }
                self.in_mod_tests = prev_tests;
                return;
            }

            "function_item" | "function_signature_item" => {
                let name = node
                    .child_by_field_name("name")
                    .and_then(|n| self.text(n))
                    .map(str::to_string);
                let has_self = node
                    .child_by_field_name("parameters")
                    .is_some_and(|params| self.rust_params_have_self(params));
                let enclosing = self.current_owner().cloned();
                let scope = if has_self {
                    SymbolDefScope::Method
                } else if enclosing.is_some() && self.fn_depth == 0 {
                    SymbolDefScope::Associated
                } else {
                    SymbolDefScope::TopLevel
                };
                if let Some(name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "fn",
                        name,
                        scope,
                        owner: if self.fn_depth == 0 {
                            enclosing.as_ref().map(|e| e.owner.clone())
                        } else {
                            None
                        },
                        trait_name: if self.fn_depth == 0 {
                            enclosing.as_ref().and_then(|e| e.trait_name.clone())
                        } else {
                            None
                        },
                        owner_is_trait: self.fn_depth == 0
                            && enclosing.as_ref().is_some_and(|e| e.is_trait),
                        is_file_private: self.in_mod_tests || self.fn_depth > 0,
                    });
                }

                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                let name_node = node.child_by_field_name("name");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_rust(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "struct_item" | "enum_item" | "type_item" | "const_item" | "static_item"
            | "macro_definition" => {
                let kind = match node.kind() {
                    "struct_item" => "struct",
                    "enum_item" => "enum",
                    "type_item" => "type",
                    "const_item" => "const",
                    "static_item" => "static",
                    "macro_definition" => "macro_rules!",
                    _ => unreachable!(),
                };
                let name_node = node.child_by_field_name("name");
                let enclosing = self.current_owner().cloned();
                let is_associated =
                    matches!(kind, "const" | "type") && enclosing.is_some() && self.fn_depth == 0;
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind,
                        name: name.to_string(),
                        scope: if is_associated {
                            SymbolDefScope::Associated
                        } else {
                            SymbolDefScope::TopLevel
                        },
                        owner: if is_associated {
                            enclosing.as_ref().map(|e| e.owner.clone())
                        } else {
                            None
                        },
                        trait_name: if is_associated {
                            enclosing.as_ref().and_then(|e| e.trait_name.clone())
                        } else {
                            None
                        },
                        owner_is_trait: is_associated
                            && enclosing.as_ref().is_some_and(|e| e.is_trait),
                        is_file_private: self.in_mod_tests || self.fn_depth > 0,
                    });
                }
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_rust(child);
                }
                return;
            }

            "block" => {
                self.local_scopes.push(HashSet::new());
                self.visit_children(node);
                self.local_scopes.pop();
                return;
            }

            "closure_expression" => {
                self.local_scopes.push(HashSet::new());
                if let Some(params) = node.child_by_field_name("parameters") {
                    self.bind_rust_pattern(params);
                    // Visit any type annotations inside closure parameters
                    self.visit_rust_param_types(params);
                }
                if let Some(ret) = node.child_by_field_name("return_type") {
                    self.visit_rust(ret);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit_rust(body);
                }
                self.local_scopes.pop();
                return;
            }

            "parameter" => {
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.bind_rust_pattern(pat);
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_rust(ty);
                }
                return;
            }

            "let_declaration" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_rust(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                if let Some(alt) = node.child_by_field_name("alternative") {
                    self.visit_rust(alt);
                }
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.visit_rust_pattern_refs(pat);
                    self.bind_rust_pattern(pat);
                }
                return;
            }

            "let_condition" => {
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.visit_rust_pattern_refs(pat);
                    self.bind_rust_pattern(pat);
                }
                return;
            }

            "for_expression" => {
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                self.local_scopes.push(HashSet::new());
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.bind_rust_pattern(pat);
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit_rust(body);
                }
                self.local_scopes.pop();
                return;
            }

            "match_arm" => {
                self.local_scopes.push(HashSet::new());
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.visit_rust_pattern_refs(pat);
                    self.bind_rust_pattern(pat);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                self.local_scopes.pop();
                return;
            }

            "field_declaration" => {
                // Skip field name; visit field type only.
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_rust(ty);
                }
                return;
            }

            "field_initializer" => {
                // `Foo { field: value }` — skip `field`, visit `value`.
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                return;
            }

            "shorthand_field_initializer" => {
                // `Foo { field }` — `field` IS a variable reference.
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            "use_as_clause" => {
                if let Some(path) = node.child_by_field_name("path") {
                    self.visit_rust(path);
                }
                return;
            }

            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function") {
                    self.visit_rust_callee(func);
                }
                if let Some(args) = node.child_by_field_name("arguments") {
                    self.visit_rust(args);
                }
                return;
            }

            "macro_invocation" => {
                if let Some(mac) = node.child_by_field_name("macro") {
                    self.visit_rust_callee(mac);
                }
                // Visit tokens inside macro arguments while skipping strings/comments/numbers.
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "token_tree" {
                        self.visit_rust(child);
                    }
                }
                return;
            }

            "field_expression" => {
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                if let Some(field) = node.child_by_field_name("field")
                    && let Some(name) = self.text(field)
                {
                    let qualifier = node
                        .child_by_field_name("value")
                        .and_then(|v| self.rust_receiver_ident(v));
                    self.push_usage(
                        field,
                        name,
                        SymbolUsageRole::Member { is_call: false },
                        qualifier,
                        false,
                    );
                }
                return;
            }

            "scoped_identifier" | "scoped_type_identifier" => {
                let is_type = node.kind() == "scoped_type_identifier";
                if let Some(path) = node.child_by_field_name("path") {
                    self.visit_rust(path);
                }
                if let Some(name_node) = node.child_by_field_name("name")
                    && let Some(name) = self.text(name_node)
                {
                    let qualifier = node
                        .child_by_field_name("path")
                        .and_then(|p| self.rust_path_tail_ident(p));
                    self.push_usage(
                        name_node,
                        name,
                        SymbolUsageRole::PathQualified { is_call: false },
                        qualifier,
                        is_type,
                    );
                }
                return;
            }

            "type_identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        true,
                    );
                }
                return;
            }

            "identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            _ => {}
        }

        self.visit_children(node);
    }

    fn visit_rust_attribute(&mut self, node: tree_sitter::Node<'_>) {
        // Keep `#[derive(Foo, Bar)]`; ignore built-in metadata attributes like `#[cfg(test)]`.
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "attribute" {
                let Some(first) = child.named_child(0) else {
                    continue;
                };
                if let Some(name) = self.text(first) {
                    if name == "derive" {
                        if let Some(args) = child.child_by_field_name("arguments") {
                            self.visit_rust(args);
                        }
                    } else if !matches!(
                        name,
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
                    ) {
                        self.visit_rust(child);
                    }
                }
            }
        }
    }

    fn visit_rust_callee(&mut self, func: tree_sitter::Node<'_>) {
        match func.kind() {
            "generic_function" => {
                if let Some(inner) = func.child_by_field_name("function") {
                    self.visit_rust_callee(inner);
                }
                if let Some(targs) = func.child_by_field_name("type_arguments") {
                    self.visit_rust(targs);
                }
            }
            "field_expression" => {
                if let Some(val) = func.child_by_field_name("value") {
                    self.visit_rust(val);
                }
                if let Some(field) = func.child_by_field_name("field")
                    && let Some(name) = self.text(field)
                {
                    let qualifier = func
                        .child_by_field_name("value")
                        .and_then(|v| self.rust_receiver_ident(v));
                    self.push_usage(
                        field,
                        name,
                        SymbolUsageRole::Member { is_call: true },
                        qualifier,
                        false,
                    );
                }
            }
            "scoped_identifier" => {
                if let Some(path) = func.child_by_field_name("path") {
                    self.visit_rust(path);
                }
                if let Some(name_node) = func.child_by_field_name("name")
                    && let Some(name) = self.text(name_node)
                {
                    let qualifier = func
                        .child_by_field_name("path")
                        .and_then(|p| self.rust_path_tail_ident(p));
                    self.push_usage(
                        name_node,
                        name,
                        SymbolUsageRole::PathQualified { is_call: true },
                        qualifier,
                        false,
                    );
                }
            }
            "identifier" => {
                if let Some(name) = self.text(func) {
                    self.push_usage(
                        func,
                        name,
                        SymbolUsageRole::Bare { is_call: true },
                        None,
                        false,
                    );
                }
            }
            _ => self.visit_rust(func),
        }
    }

    fn rust_params_have_self(&self, params: tree_sitter::Node<'_>) -> bool {
        let mut cursor = params.walk();
        for child in params.children(&mut cursor) {
            if child.kind() == "self_parameter" {
                return true;
            }
        }
        false
    }

    fn rust_base_type_name(&self, node: tree_sitter::Node<'_>) -> Option<String> {
        match node.kind() {
            "type_identifier" | "identifier" => self.text(node).map(str::to_string),
            "generic_type" => node
                .child_by_field_name("type")
                .and_then(|n| self.rust_base_type_name(n)),
            "scoped_type_identifier" | "scoped_identifier" => node
                .child_by_field_name("name")
                .and_then(|n| self.text(n))
                .map(str::to_string),
            "reference_type" | "pointer_type" => node
                .child_by_field_name("type")
                .and_then(|n| self.rust_base_type_name(n)),
            _ => None,
        }
    }

    fn rust_receiver_ident(&self, node: tree_sitter::Node<'_>) -> Option<String> {
        match node.kind() {
            "identifier" | "self" => self.text(node).map(str::to_string),
            _ => None,
        }
    }

    fn rust_path_tail_ident(&self, node: tree_sitter::Node<'_>) -> Option<String> {
        match node.kind() {
            "identifier" | "type_identifier" | "self" | "super" | "crate" | "metavariable" => {
                self.text(node).map(str::to_string)
            }
            "scoped_identifier" | "scoped_type_identifier" => node
                .child_by_field_name("name")
                .and_then(|n| self.text(n))
                .map(str::to_string),
            "generic_type" => node
                .child_by_field_name("type")
                .and_then(|n| self.rust_path_tail_ident(n)),
            "bracketed_type" => node
                .named_child(0)
                .and_then(|n| self.rust_path_tail_ident(n)),
            _ => None,
        }
    }

    fn bind_rust_pattern(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "identifier" => {
                if let Some(name) = self.text(node) {
                    // Uppercase identifiers in patterns (e.g. `None`, `Foo`) are enum variants/consts, not bindings.
                    if name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_') {
                        self.bind_local(name);
                    }
                }
            }
            "shorthand_field_identifier" => {
                if let Some(name) = self.text(node) {
                    self.bind_local(name);
                }
            }
            "field_pattern" => {
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.bind_rust_pattern(pat);
                } else if let Some(name) = node.child_by_field_name("name")
                    && let Some(text) = self.text(name)
                {
                    self.bind_local(text);
                }
            }
            "tuple_struct_pattern" | "struct_pattern" => {
                let type_node = node.child_by_field_name("type");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == type_node {
                        continue;
                    }
                    self.bind_rust_pattern(child);
                }
            }
            "scoped_identifier" | "type_identifier" => {}
            _ => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    self.bind_rust_pattern(child);
                }
            }
        }
    }

    fn visit_rust_pattern_refs(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "tuple_struct_pattern" | "struct_pattern" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_rust(ty);
                }
                let type_node = node.child_by_field_name("type");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == type_node {
                        continue;
                    }
                    self.visit_rust_pattern_refs(child);
                }
            }
            "scoped_identifier" => self.visit_rust(node),
            "field_pattern" => {
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.visit_rust_pattern_refs(pat);
                }
            }
            "match_pattern" => {
                if let Some(cond) = node.child_by_field_name("condition") {
                    self.visit_rust(cond);
                }
                let cond_node = node.child_by_field_name("condition");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == cond_node {
                        continue;
                    }
                    self.visit_rust_pattern_refs(child);
                }
            }
            "identifier" => {
                if let Some(name) = self.text(node)
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
            }
            _ => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    self.visit_rust_pattern_refs(child);
                }
            }
        }
    }

    fn visit_rust_param_types(&mut self, node: tree_sitter::Node<'_>) {
        if node.kind() == "parameter" {
            if let Some(ty) = node.child_by_field_name("type") {
                self.visit_rust(ty);
            }
            return;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit_rust_param_types(child);
        }
    }

    // -----------------------------------------------------------------------
    // TypeScript / JavaScript
    // -----------------------------------------------------------------------

    fn visit_ts_js(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "comment" | "string" | "string_fragment" | "number" | "regex" => return,

            "template_string" => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "template_substitution" {
                        self.visit_children(child);
                    }
                }
                return;
            }

            "class_declaration" | "abstract_class_declaration" => {
                let name_node = node.child_by_field_name("name");
                let name = name_node.and_then(|n| self.text(n)).map(str::to_string);
                if let Some(ref name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "class",
                        name: name.clone(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                let pushed = if let Some(owner) = name {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name: None,
                        is_trait: false,
                        receiver_var: None,
                    });
                    true
                } else {
                    false
                };
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "interface_declaration" => {
                let name_node = node.child_by_field_name("name");
                let name = name_node.and_then(|n| self.text(n)).map(str::to_string);
                if let Some(ref name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "interface",
                        name: name.clone(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                let pushed = if let Some(owner) = name {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name: None,
                        is_trait: true,
                        receiver_var: None,
                    });
                    true
                } else {
                    false
                };
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "type_alias_declaration" | "enum_declaration" => {
                let kind = if node.kind() == "enum_declaration" {
                    "enum"
                } else {
                    "type"
                };
                let name_node = node.child_by_field_name("name");
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind,
                        name: name.to_string(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                return;
            }

            "function_declaration" | "generator_function_declaration" => {
                let name_node = node.child_by_field_name("name");
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "function",
                        name: name.to_string(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "method_definition" | "method_signature" => {
                let name_node = node.child_by_field_name("name");
                let mut is_static = false;
                let mut is_private = false;
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "static" {
                        is_static = true;
                    } else if child.kind() == "accessibility_modifier"
                        && self.text(child) == Some("private")
                    {
                        is_private = true;
                    }
                }
                let enclosing = self.current_owner().cloned();
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "method",
                        name: name.to_string(),
                        scope: if is_static {
                            SymbolDefScope::Associated
                        } else {
                            SymbolDefScope::Method
                        },
                        owner: enclosing.as_ref().map(|e| e.owner.clone()),
                        trait_name: None,
                        owner_is_trait: enclosing.as_ref().is_some_and(|e| e.is_trait),
                        is_file_private: is_private,
                    });
                }
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "arrow_function" | "function_expression" => {
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                if let Some(param) = node.child_by_field_name("parameter") {
                    self.bind_ts_pattern(param);
                }
                let param_node = node.child_by_field_name("parameter");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == param_node {
                        continue;
                    }
                    self.visit_ts_js(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "statement_block" => {
                self.local_scopes.push(HashSet::new());
                self.visit_children(node);
                self.local_scopes.pop();
                return;
            }

            "lexical_declaration" => {
                let decl_kind = node
                    .child(0)
                    .and_then(|c| self.text(c))
                    .map(|k| if k == "let" { "let" } else { "const" })
                    .unwrap_or("const");
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "variable_declarator" {
                        if self.fn_depth == 0
                            && let Some(name_node) = child.child_by_field_name("name")
                            && name_node.kind() == "identifier"
                            && let Some(name) = self.text(name_node)
                        {
                            self.definitions.push(SourceSymbolDef {
                                line: Self::line_of(node),
                                kind: decl_kind,
                                name: name.to_string(),
                                scope: SymbolDefScope::TopLevel,
                                owner: None,
                                trait_name: None,
                                owner_is_trait: false,
                                is_file_private: false,
                            });
                        }
                        self.visit_ts_js(child);
                    }
                }
                return;
            }

            "variable_declarator" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_ts_js(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_ts_js(val);
                }
                if let Some(name) = node.child_by_field_name("name") {
                    self.bind_ts_pattern(name);
                }
                return;
            }

            "required_parameter" | "optional_parameter" => {
                if let Some(pat) = node.child_by_field_name("pattern") {
                    self.bind_ts_pattern(pat);
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_ts_js(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_ts_js(val);
                }
                return;
            }

            "formal_parameters" => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    match child.kind() {
                        "identifier" | "object_pattern" | "array_pattern" | "rest_pattern" => {
                            self.bind_ts_pattern(child);
                        }
                        "assignment_pattern" => {
                            if let Some(left) = child.child_by_field_name("left") {
                                self.bind_ts_pattern(left);
                            }
                            if let Some(right) = child.child_by_field_name("right") {
                                self.visit_ts_js(right);
                            }
                        }
                        _ => self.visit_ts_js(child),
                    }
                }
                return;
            }

            "property_signature" | "public_field_definition" | "field_definition" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_ts_js(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_ts_js(val);
                }
                return;
            }

            "pair" => {
                if let Some(key) = node.child_by_field_name("key")
                    && key.kind() == "computed_property_name"
                {
                    self.visit_children(key);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_ts_js(val);
                }
                return;
            }

            "shorthand_property_identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            "import_specifier" => {
                if let Some(name) = node.child_by_field_name("name") {
                    self.visit_ts_js(name);
                }
                return;
            }

            "call_expression" | "new_expression" => {
                let callee_field = if node.kind() == "new_expression" {
                    "constructor"
                } else {
                    "function"
                };
                if let Some(func) = node.child_by_field_name(callee_field) {
                    self.visit_ts_callee(func);
                }
                if let Some(targs) = node.child_by_field_name("type_arguments") {
                    self.visit_ts_js(targs);
                }
                if let Some(args) = node.child_by_field_name("arguments") {
                    self.visit_ts_js(args);
                }
                return;
            }

            "member_expression" => {
                if let Some(obj) = node.child_by_field_name("object") {
                    self.visit_ts_js(obj);
                }
                if let Some(prop) = node.child_by_field_name("property")
                    && let Some(name) = self.text(prop)
                {
                    let qualifier = node
                        .child_by_field_name("object")
                        .and_then(|o| self.ts_receiver_ident(o));
                    self.push_usage(
                        prop,
                        name,
                        SymbolUsageRole::Member { is_call: false },
                        qualifier,
                        false,
                    );
                }
                return;
            }

            "type_identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        true,
                    );
                }
                return;
            }

            "identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            _ => {}
        }

        self.visit_children(node);
    }

    fn visit_ts_callee(&mut self, func: tree_sitter::Node<'_>) {
        match func.kind() {
            "member_expression" => {
                if let Some(obj) = func.child_by_field_name("object") {
                    self.visit_ts_js(obj);
                }
                if let Some(prop) = func.child_by_field_name("property")
                    && let Some(name) = self.text(prop)
                {
                    let qualifier = func
                        .child_by_field_name("object")
                        .and_then(|o| self.ts_receiver_ident(o));
                    self.push_usage(
                        prop,
                        name,
                        SymbolUsageRole::Member { is_call: true },
                        qualifier,
                        false,
                    );
                }
            }
            "identifier" => {
                if let Some(name) = self.text(func) {
                    self.push_usage(
                        func,
                        name,
                        SymbolUsageRole::Bare { is_call: true },
                        None,
                        false,
                    );
                }
            }
            _ => self.visit_ts_js(func),
        }
    }

    fn ts_receiver_ident(&self, node: tree_sitter::Node<'_>) -> Option<String> {
        match node.kind() {
            "identifier" | "this" | "super" => self.text(node).map(str::to_string),
            _ => None,
        }
    }

    fn bind_ts_pattern(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                if let Some(name) = self.text(node) {
                    self.bind_local(name);
                }
            }
            "pair_pattern" => {
                if let Some(val) = node.child_by_field_name("value") {
                    self.bind_ts_pattern(val);
                }
            }
            "assignment_pattern" => {
                if let Some(left) = node.child_by_field_name("left") {
                    self.bind_ts_pattern(left);
                }
            }
            _ => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    self.bind_ts_pattern(child);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Go
    // -----------------------------------------------------------------------

    fn visit_go(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "comment"
            | "interpreted_string_literal"
            | "raw_string_literal"
            | "rune_literal"
            | "int_literal"
            | "float_literal"
            | "imaginary_literal" => return,

            "function_declaration" => {
                let name_node = node.child_by_field_name("name");
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "func",
                        name: name.to_string(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: false,
                    });
                }
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_go(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "method_declaration" => {
                let name_node = node.child_by_field_name("name");
                let (recv_var, recv_type) = node
                    .child_by_field_name("receiver")
                    .map(|r| self.go_receiver_info(r))
                    .unwrap_or((None, None));
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "func",
                        name: name.to_string(),
                        scope: SymbolDefScope::Method,
                        owner: recv_type.clone(),
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: false,
                    });
                }
                let pushed = if let Some(owner) = recv_type {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name: None,
                        is_trait: false,
                        receiver_var: recv_var.clone(),
                    });
                    true
                } else {
                    false
                };
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                if let Some(ref rv) = recv_var {
                    self.bind_local(rv);
                }
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_go(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "type_spec" => {
                let name_node = node.child_by_field_name("name");
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "type",
                        name: name.to_string(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_go(child);
                }
                return;
            }

            "const_spec" | "var_spec" => {
                let kind = if node.kind() == "const_spec" {
                    "const"
                } else {
                    "var"
                };
                if let Some(name_node) = node.child_by_field_name("name")
                    && let Some(name) = self.text(name_node)
                {
                    if self.fn_depth == 0 {
                        self.definitions.push(SourceSymbolDef {
                            line: Self::line_of(node),
                            kind,
                            name: name.to_string(),
                            scope: SymbolDefScope::TopLevel,
                            owner: None,
                            trait_name: None,
                            owner_is_trait: false,
                            is_file_private: false,
                        });
                    } else {
                        self.bind_local(name);
                    }
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_go(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_go(val);
                }
                return;
            }

            "short_var_declaration" => {
                if let Some(right) = node.child_by_field_name("right") {
                    self.visit_go(right);
                }
                if let Some(left) = node.child_by_field_name("left") {
                    let mut cursor = left.walk();
                    for child in left.children(&mut cursor) {
                        if child.kind() == "identifier"
                            && let Some(name) = self.text(child)
                        {
                            self.bind_local(name);
                        }
                    }
                }
                return;
            }

            "parameter_declaration" => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "identifier"
                        && node.child_by_field_name("type") != Some(child)
                        && let Some(name) = self.text(child)
                    {
                        self.bind_local(name);
                    }
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_go(ty);
                }
                return;
            }

            "field_declaration" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_go(ty);
                }
                return;
            }

            "keyed_element" => {
                // Struct literal `Foo{Field: val}` — skip field name, visit value.
                if let Some(val) = node.named_child(1) {
                    self.visit_go(val);
                }
                return;
            }

            "block" => {
                self.local_scopes.push(HashSet::new());
                self.visit_children(node);
                self.local_scopes.pop();
                return;
            }

            "call_expression" => {
                if let Some(func) = node.child_by_field_name("function") {
                    self.visit_go_callee(func);
                }
                if let Some(args) = node.child_by_field_name("arguments") {
                    self.visit_go(args);
                }
                return;
            }

            "selector_expression" => {
                if let Some(op) = node.child_by_field_name("operand") {
                    self.visit_go(op);
                }
                if let Some(field) = node.child_by_field_name("field")
                    && let Some(name) = self.text(field)
                {
                    let qualifier = node
                        .child_by_field_name("operand")
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| self.text(o))
                        .map(str::to_string);
                    self.push_usage(
                        field,
                        name,
                        SymbolUsageRole::Member { is_call: false },
                        qualifier,
                        false,
                    );
                }
                return;
            }

            "type_identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        true,
                    );
                }
                return;
            }

            "identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            _ => {}
        }

        self.visit_children(node);
    }

    fn visit_go_callee(&mut self, func: tree_sitter::Node<'_>) {
        match func.kind() {
            "selector_expression" => {
                if let Some(op) = func.child_by_field_name("operand") {
                    self.visit_go(op);
                }
                if let Some(field) = func.child_by_field_name("field")
                    && let Some(name) = self.text(field)
                {
                    let qualifier = func
                        .child_by_field_name("operand")
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| self.text(o))
                        .map(str::to_string);
                    self.push_usage(
                        field,
                        name,
                        SymbolUsageRole::Member { is_call: true },
                        qualifier,
                        false,
                    );
                }
            }
            "identifier" => {
                if let Some(name) = self.text(func) {
                    self.push_usage(
                        func,
                        name,
                        SymbolUsageRole::Bare { is_call: true },
                        None,
                        false,
                    );
                }
            }
            _ => self.visit_go(func),
        }
    }

    fn go_receiver_info(
        &self,
        receiver_list: tree_sitter::Node<'_>,
    ) -> (Option<String>, Option<String>) {
        let mut cursor = receiver_list.walk();
        for child in receiver_list.children(&mut cursor) {
            if child.kind() == "parameter_declaration" {
                let var_name = child
                    .child_by_field_name("name")
                    .and_then(|n| self.text(n))
                    .map(str::to_string);
                let type_name = child
                    .child_by_field_name("type")
                    .and_then(|t| self.go_base_type_name(t));
                return (var_name, type_name);
            }
        }
        (None, None)
    }

    fn go_base_type_name(&self, node: tree_sitter::Node<'_>) -> Option<String> {
        match node.kind() {
            "type_identifier" | "identifier" => self.text(node).map(str::to_string),
            "pointer_type" => node.named_child(0).and_then(|n| self.go_base_type_name(n)),
            "generic_type" => node
                .child_by_field_name("type")
                .and_then(|n| self.go_base_type_name(n)),
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // Python
    // -----------------------------------------------------------------------

    fn visit_python(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "comment" | "integer" | "float" | "none" | "true" | "false" => return,

            "string" => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "interpolation"
                        && let Some(expr) = child.child_by_field_name("expression")
                    {
                        self.visit_python(expr);
                    }
                }
                return;
            }

            "class_definition" => {
                let name_node = node.child_by_field_name("name");
                let name = name_node.and_then(|n| self.text(n)).map(str::to_string);
                if let Some(ref name) = name {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "class",
                        name: name.clone(),
                        scope: SymbolDefScope::TopLevel,
                        owner: None,
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                let pushed = if let Some(owner) = name {
                    self.owners.push(OwnerContext {
                        owner,
                        trait_name: None,
                        is_trait: false,
                        receiver_var: None,
                    });
                    true
                } else {
                    false
                };
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_python(child);
                }
                if pushed {
                    self.owners.pop();
                }
                return;
            }

            "function_definition" => {
                let name_node = node.child_by_field_name("name");
                let enclosing = self.current_owner().cloned();
                let takes_self = node
                    .child_by_field_name("parameters")
                    .is_some_and(|p| self.python_params_have_self(p));
                let scope = if takes_self {
                    SymbolDefScope::Method
                } else {
                    SymbolDefScope::TopLevel
                };
                if let Some(name) = name_node.and_then(|n| self.text(n)) {
                    self.definitions.push(SourceSymbolDef {
                        line: Self::line_of(node),
                        kind: "def",
                        name: name.to_string(),
                        scope,
                        owner: if self.fn_depth == 0 {
                            enclosing.as_ref().map(|e| e.owner.clone())
                        } else {
                            None
                        },
                        trait_name: None,
                        owner_is_trait: false,
                        is_file_private: self.fn_depth > 0,
                    });
                }
                self.fn_depth += 1;
                self.local_scopes.push(HashSet::new());
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if Some(child) == name_node {
                        continue;
                    }
                    self.visit_python(child);
                }
                self.local_scopes.pop();
                self.fn_depth -= 1;
                return;
            }

            "parameters" => {
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    self.visit_python_param(child);
                }
                return;
            }

            "assignment" => {
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_python(ty);
                }
                if let Some(right) = node.child_by_field_name("right") {
                    self.visit_python(right);
                }
                if let Some(left) = node.child_by_field_name("left") {
                    match left.kind() {
                        "identifier" => {
                            if let Some(name) = self.text(left) {
                                self.bind_local(name);
                            }
                        }
                        "pattern_list" | "tuple_pattern" => {
                            self.bind_python_pattern(left);
                        }
                        _ => self.visit_python(left),
                    }
                }
                return;
            }

            "keyword_argument" => {
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_python(val);
                }
                return;
            }

            "aliased_import" => {
                if let Some(name) = node.child_by_field_name("name") {
                    self.visit_python(name);
                }
                return;
            }

            "call" => {
                if let Some(func) = node.child_by_field_name("function") {
                    self.visit_python_callee(func);
                }
                if let Some(args) = node.child_by_field_name("arguments") {
                    self.visit_python(args);
                }
                return;
            }

            "attribute" => {
                if let Some(obj) = node.child_by_field_name("object") {
                    self.visit_python(obj);
                }
                if let Some(attr) = node.child_by_field_name("attribute")
                    && let Some(name) = self.text(attr)
                {
                    let qualifier = node
                        .child_by_field_name("object")
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| self.text(o))
                        .map(str::to_string);
                    self.push_usage(
                        attr,
                        name,
                        SymbolUsageRole::Member { is_call: false },
                        qualifier,
                        false,
                    );
                }
                return;
            }

            "identifier" => {
                if let Some(name) = self.text(node) {
                    self.push_usage(
                        node,
                        name,
                        SymbolUsageRole::Bare { is_call: false },
                        None,
                        false,
                    );
                }
                return;
            }

            _ => {}
        }

        self.visit_children(node);
    }

    fn visit_python_callee(&mut self, func: tree_sitter::Node<'_>) {
        match func.kind() {
            "attribute" => {
                if let Some(obj) = func.child_by_field_name("object") {
                    self.visit_python(obj);
                }
                if let Some(attr) = func.child_by_field_name("attribute")
                    && let Some(name) = self.text(attr)
                {
                    let qualifier = func
                        .child_by_field_name("object")
                        .filter(|o| o.kind() == "identifier")
                        .and_then(|o| self.text(o))
                        .map(str::to_string);
                    self.push_usage(
                        attr,
                        name,
                        SymbolUsageRole::Member { is_call: true },
                        qualifier,
                        false,
                    );
                }
            }
            "identifier" => {
                if let Some(name) = self.text(func) {
                    self.push_usage(
                        func,
                        name,
                        SymbolUsageRole::Bare { is_call: true },
                        None,
                        false,
                    );
                }
            }
            _ => self.visit_python(func),
        }
    }

    fn visit_python_param(&mut self, node: tree_sitter::Node<'_>) {
        match node.kind() {
            "identifier" => {
                if let Some(name) = self.text(node) {
                    self.bind_local(name);
                }
            }
            "typed_parameter" => {
                if let Some(first) = node.named_child(0)
                    && first.kind() == "identifier"
                    && let Some(name) = self.text(first)
                {
                    self.bind_local(name);
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_python(ty);
                }
            }
            "default_parameter" | "typed_default_parameter" => {
                if let Some(name_node) = node.child_by_field_name("name")
                    && let Some(name) = self.text(name_node)
                {
                    self.bind_local(name);
                }
                if let Some(ty) = node.child_by_field_name("type") {
                    self.visit_python(ty);
                }
                if let Some(val) = node.child_by_field_name("value") {
                    self.visit_python(val);
                }
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                if let Some(inner) = node.named_child(0)
                    && let Some(name) = self.text(inner)
                {
                    self.bind_local(name);
                }
            }
            _ => {}
        }
    }

    fn bind_python_pattern(&mut self, node: tree_sitter::Node<'_>) {
        if node.kind() == "identifier" {
            if let Some(name) = self.text(node) {
                self.bind_local(name);
            }
            return;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.bind_python_pattern(child);
        }
    }

    fn python_params_have_self(&self, params: tree_sitter::Node<'_>) -> bool {
        let mut cursor = params.walk();
        if let Some(child) = params.named_children(&mut cursor).next() {
            let ident = match child.kind() {
                "identifier" => self.text(child),
                "typed_parameter" => child.named_child(0).and_then(|n| self.text(n)),
                "default_parameter" | "typed_default_parameter" => {
                    child.child_by_field_name("name").and_then(|n| self.text(n))
                }
                _ => None,
            };
            return matches!(ident, Some("self" | "cls"));
        }
        false
    }
}
