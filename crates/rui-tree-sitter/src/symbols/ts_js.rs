use std::collections::HashSet;

use rui_core::source::{SourceSymbolDef, SymbolDefScope, SymbolUsageRole};

use super::{Extractor, OwnerContext};

impl<'a> Extractor<'a> {
    pub(super) fn visit_ts_js(&mut self, node: tree_sitter::Node<'_>) {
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
}
