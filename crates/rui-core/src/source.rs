/// One named scope, independent of parser syntax node types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSegment {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopePath {
    pub segments: Vec<ScopeSegment>,
}

impl ScopePath {
    pub fn display(&self) -> String {
        self.segments
            .iter()
            .map(|s| format!("{} {}", s.kind, s.name))
            .collect::<Vec<_>>()
            .join(" > ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileImports {
    pub file_index: usize,
    pub imports: Vec<String>,
}

/// How a symbol definition is scoped syntactically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolDefScope {
    /// Free / top-level / module-level declaration.
    TopLevel,
    /// Instance method (takes `self`/`&self` in Rust, has receiver in Go,
    /// class method in TS/JS, `def f(self/cls)` in Python).
    Method,
    /// Associated function / static method inside a type/impl/class without `self`.
    Associated,
}

/// How an identifier is used syntactically at a reference site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolUsageRole {
    /// Bare identifier (`foo()`, `foo`, `x: Foo`).
    Bare { is_call: bool },
    /// Member access via `.` or `?.` (`obj.foo()`, `obj.foo`).
    Member { is_call: bool },
    /// Path-qualified via `::` (`Foo::bar()`, `crate::bar`).
    PathQualified { is_call: bool },
}

/// One symbol definition extracted from an AST parse of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSymbolDef {
    /// 1-based line number.
    pub line: u64,
    pub kind: &'static str,
    pub name: String,
    pub scope: SymbolDefScope,
    /// Enclosing type / impl target / receiver / class / trait base identifier.
    pub owner: Option<String>,
    /// Trait name for Rust `impl Trait for Type` blocks.
    pub trait_name: Option<String>,
    /// True when defined inside a trait / interface / protocol.
    pub owner_is_trait: bool,
    /// True when explicitly file-private (e.g. `private` member or Rust `mod tests` helper).
    pub is_file_private: bool,
}

/// One symbol usage extracted from an AST parse of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSymbolUsage {
    /// 1-based line number.
    pub line: u64,
    pub name: String,
    pub role: SymbolUsageRole,
    /// Immediate qualifier before `.` or `::` (e.g. `"Foo"` in `Foo::new()`, `"self"` in `self.bar()`).
    pub qualifier: Option<String>,
    /// Enclosing type / impl target / receiver / class name at this usage site.
    pub enclosing_owner: Option<String>,
    /// True when `name` is shadowed by a local variable or parameter in enclosing scope.
    pub is_locally_bound: bool,
    /// True when this identifier appears in a type position (e.g. `x: Foo`, `-> Foo`).
    pub is_type_position: bool,
}

/// Structural symbol analysis for a single source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbolAnalysis {
    pub definitions: Vec<SourceSymbolDef>,
    pub usages: Vec<SourceSymbolUsage>,
}

/// Immutable analysis shared by a review session and its background workers.
pub trait SourceAnalyzer: Send + Sync {
    /// Returns scopes in the same order and length as the 1-based rows; row zero has no scope.
    fn scopes(&self, path: &str, source: &str, rows: &[usize]) -> Vec<Option<ScopePath>>;
    /// Compact control-flow headers enclosing each 1-based row inside its enclosing scope
    /// (e.g. `["if self.local_mode", "match key.code"]`).
    fn control_context(&self, _path: &str, _source: &str, rows: &[usize]) -> Vec<Vec<String>> {
        vec![Vec::new(); rows.len()]
    }
    fn imports(&self, path: &str, source: &str) -> Vec<String>;
    /// Resolves a batch against candidate paths, returning (importer, dependency) indices.
    fn resolve_imports(&self, paths: &[&str], imports: &[FileImports]) -> Vec<(usize, usize)>;
    /// Structural definitions and symbol usages for a single source file.
    ///
    /// Returns `None` when the analyzer does not support this file's language.
    fn file_symbols(&self, _path: &str, _source: &str) -> Option<FileSymbolAnalysis> {
        None
    }
}
