use std::collections::HashSet;

use rui_core::source::{SourceSymbolDef, SymbolDefScope, SymbolUsageRole};

use super::{Extractor, OwnerContext};

impl<'a> Extractor<'a> {
    pub(super) fn visit_python(&mut self, node: tree_sitter::Node<'_>) {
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
