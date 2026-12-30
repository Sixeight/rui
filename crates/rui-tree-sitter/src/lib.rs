use std::collections::HashMap;
use std::sync::Arc;

use rui_core::source::{FileImports, FileSymbolAnalysis, ScopePath, ScopeSegment, SourceAnalyzer};

mod builtins;
mod imports;
#[cfg(any(
    feature = "rust",
    feature = "typescript",
    feature = "javascript",
    feature = "go",
    feature = "python"
))]
mod symbols;

pub type ImportExtractor = fn(tree_sitter::Node<'_>, &[u8], &mut Vec<String>);
pub type ImportResolver = fn(&str, &str, &[&str]) -> Option<usize>;
pub type SymbolExtractor = fn(tree_sitter::Node<'_>, &[u8]) -> FileSymbolAnalysis;

pub struct ScopeRule {
    pub node_kind: String,
    pub display_kind: String,
    pub name_fields: Vec<String>,
}

impl ScopeRule {
    pub fn new(node_kind: &str, display_kind: &str, name_fields: &[&str]) -> Self {
        Self {
            node_kind: node_kind.to_owned(),
            display_kind: display_kind.to_owned(),
            name_fields: name_fields
                .iter()
                .map(|field| (*field).to_owned())
                .collect(),
        }
    }
}

pub struct LanguageConfig {
    pub language: tree_sitter::Language,
    pub scopes: Vec<ScopeRule>,
    /// Control-flow node kinds shown as structural context inside a function scope.
    pub control_kinds: Vec<String>,
    /// Called once with the root node; the callback traverses any required descendants.
    pub imports: ImportExtractor,
    /// None uses the builtin module-path resolver.
    pub resolve_import: Option<ImportResolver>,
    /// Optional per-language symbol extractor used by `SourceAnalyzer::file_symbols`.
    pub symbols: Option<SymbolExtractor>,
}

impl LanguageConfig {
    pub fn new(language: tree_sitter::Language) -> Self {
        Self {
            language,
            scopes: Vec::new(),
            control_kinds: Vec::new(),
            imports: empty_imports,
            resolve_import: None,
            symbols: None,
        }
    }
}

fn empty_imports(_: tree_sitter::Node<'_>, _: &[u8], _: &mut Vec<String>) {}

#[derive(Default)]
pub struct LanguageRegistry {
    languages: HashMap<String, Arc<LanguageConfig>>,
    file_names: HashMap<String, Arc<LanguageConfig>>,
}

impl LanguageRegistry {
    pub fn with_builtins() -> Self {
        let mut registry = Self::default();
        builtins::register(&mut registry);
        registry
    }

    /// The most recently registered config replaces an extension's previous config.
    pub fn register(&mut self, extensions: &[&str], config: LanguageConfig) {
        let config = Arc::new(config);
        for extension in extensions {
            self.languages
                .insert((*extension).to_owned(), Arc::clone(&config));
        }
    }

    /// Exact basenames take precedence over extensions; the latest registration replaces a name.
    pub fn register_file_names(&mut self, names: &[&str], config: LanguageConfig) {
        let config = Arc::new(config);
        for name in names {
            self.file_names
                .insert((*name).to_owned(), Arc::clone(&config));
        }
    }

    fn language(&self, path: &str) -> Option<&LanguageConfig> {
        if let Some(config) = path
            .rsplit(['/', '\\'])
            .next()
            .and_then(|name| self.file_names.get(name))
        {
            return Some(config.as_ref());
        }

        self.languages
            .get(path.rsplit('.').next()?)
            .map(Arc::as_ref)
    }
}

impl SourceAnalyzer for LanguageRegistry {
    fn scopes(&self, path: &str, source: &str, rows: &[usize]) -> Vec<Option<ScopePath>> {
        let absent = || vec![None; rows.len()];
        let Some(config) = self.language(path) else {
            return absent();
        };
        let mut parser = tree_sitter::Parser::new();
        if parser.set_language(&config.language).is_err() {
            return absent();
        }
        let Some(tree) = parser.parse(source, None) else {
            return absent();
        };
        rows.iter()
            .map(|&line| {
                if line == 0 {
                    return None;
                }
                let target = tree_sitter::Point::new(line - 1, 0);
                let mut node = tree
                    .root_node()
                    .descendant_for_point_range(target, target)?;
                let mut segments = Vec::new();
                loop {
                    if let Some(rule) = config
                        .scopes
                        .iter()
                        .find(|rule| rule.node_kind == node.kind())
                        && let Some(name) = rule.name_fields.iter().find_map(|field| {
                            node.child_by_field_name(field)
                                .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                        })
                    {
                        segments.push(ScopeSegment {
                            kind: rule.display_kind.clone(),
                            name: name.to_owned(),
                        });
                    }
                    match node.parent() {
                        Some(parent) => node = parent,
                        None => break,
                    }
                }
                if segments.is_empty() {
                    return None;
                }
                segments.reverse();
                Some(ScopePath { segments })
            })
            .collect()
    }

    fn control_context(&self, path: &str, source: &str, rows: &[usize]) -> Vec<Vec<String>> {
        let absent = || vec![Vec::new(); rows.len()];
        let Some(config) = self.language(path) else {
            return absent();
        };
        if config.control_kinds.is_empty() {
            return absent();
        }
        let mut parser = tree_sitter::Parser::new();
        if parser.set_language(&config.language).is_err() {
            return absent();
        }
        let Some(tree) = parser.parse(source, None) else {
            return absent();
        };
        let source_lines: Vec<&str> = source.lines().collect();
        rows.iter()
            .map(|&line| {
                if line == 0 {
                    return Vec::new();
                }
                let row_idx = line - 1;
                let col = source_lines
                    .get(row_idx)
                    .and_then(|text| text.bytes().position(|b| !b.is_ascii_whitespace()))
                    .unwrap_or(0);
                let target = tree_sitter::Point::new(row_idx, col);
                let Some(mut node) = tree.root_node().descendant_for_point_range(target, target)
                else {
                    return Vec::new();
                };
                let mut headers = Vec::new();
                loop {
                    let kind = node.kind();
                    if config.scopes.iter().any(|rule| rule.node_kind == kind) {
                        break;
                    }
                    if node.start_position().row != row_idx
                        && config.control_kinds.iter().any(|k| k == kind)
                        && let Some(header) = compact_control_header(node, source.as_bytes())
                    {
                        headers.push(header);
                    }
                    match node.parent() {
                        Some(parent) => node = parent,
                        None => break,
                    }
                }
                headers.reverse();
                if headers.len() > 3 {
                    headers.drain(0..(headers.len() - 3));
                }
                headers
            })
            .collect()
    }

    fn imports(&self, path: &str, source: &str) -> Vec<String> {
        let Some(config) = self.language(path) else {
            return Vec::new();
        };
        let mut parser = tree_sitter::Parser::new();
        if parser.set_language(&config.language).is_err() {
            return Vec::new();
        }
        let Some(tree) = parser.parse(source, None) else {
            return Vec::new();
        };
        let mut imports = Vec::new();
        (config.imports)(tree.root_node(), source.as_bytes(), &mut imports);
        imports.sort();
        imports.dedup();
        imports
    }

    fn resolve_imports(&self, paths: &[&str], imports: &[FileImports]) -> Vec<(usize, usize)> {
        let path_index = imports::build_path_index(paths);
        let mut edges = Vec::new();
        for file in imports {
            let Some(path) = paths.get(file.file_index) else {
                continue;
            };
            let Some(config) = self.language(path) else {
                continue;
            };
            for import in &file.imports {
                let target = match config.resolve_import {
                    Some(resolve) => resolve(path, import, paths),
                    None => imports::resolve_import(path, import, &path_index),
                };
                if let Some(target) =
                    target.filter(|&target| target < paths.len() && target != file.file_index)
                {
                    edges.push((file.file_index, target));
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    fn file_symbols(&self, path: &str, source: &str) -> Option<FileSymbolAnalysis> {
        let config = self.language(path)?;
        let extract = config.symbols?;
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&config.language).ok()?;
        let tree = parser.parse(source, None)?;
        Some(extract(tree.root_node(), source.as_bytes()))
    }
}

#[cfg(all(test, feature = "builtins"))]
mod tests;

fn compact_control_header(node: tree_sitter::Node<'_>, source: &[u8]) -> Option<String> {
    const MAX_HEADER_CHARS: usize = 40;
    let raw = node.utf8_text(source).ok()?;
    let first_line = raw.lines().next()?.trim();
    let trimmed = first_line
        .trim_end_matches('{')
        .trim_end_matches(':')
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_HEADER_CHARS {
        Some(collapsed)
    } else {
        let cut: String = collapsed.chars().take(MAX_HEADER_CHARS - 1).collect();
        Some(format!("{cut}…"))
    }
}
