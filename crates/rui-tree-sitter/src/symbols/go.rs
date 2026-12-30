use std::collections::HashSet;

use rui_core::source::{SourceSymbolDef, SymbolDefScope, SymbolUsageRole};

use super::{Extractor, OwnerContext};

impl<'a> Extractor<'a> {
    pub(super) fn visit_go(&mut self, node: tree_sitter::Node<'_>) {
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
}
