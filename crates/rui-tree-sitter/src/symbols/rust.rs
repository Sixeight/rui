use std::collections::HashSet;

use rui_core::source::{SourceSymbolDef, SymbolDefScope, SymbolUsageRole};

use super::{Extractor, OwnerContext};

impl<'a> Extractor<'a> {
    pub(super) fn visit_rust(&mut self, node: tree_sitter::Node<'_>) {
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
}
