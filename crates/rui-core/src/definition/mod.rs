//! Definition and reference lookup over diff lines, refined with optional
//! AST analysis when a local checkout or worktree is available.

mod lang;
mod lexer;
mod matching;
mod parser;
mod workspace;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::source::{
    FileSymbolAnalysis, SourceAnalyzer, SourceSymbolDef, SourceSymbolUsage, SymbolDefScope,
};
use crate::types::{DiffFile, DiffLine, DiffWalkKind, walk_diff};

use lang::{Lang, lang_for_path};
use lexer::{HunkLexState, lex_code_tokens, usages_from_tokens};
use matching::same_directory;
use parser::{OwnerStack, fallback_definition_info};

pub use lang::is_supported_path;
pub use matching::{
    cursor_line_definition, cursor_line_usages, is_def_compatible_with_def,
    is_usage_compatible_with_def, resolve_definition_info,
};
pub use parser::{definition_in_line, identifiers_in_line};
pub use workspace::{
    WorkspaceDefinitionSite, find_workspace_definitions, find_workspace_definitions_for_usages,
};

/// Where a definition sits in the rendered diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionSite {
    pub file_index: usize,
    pub diff_idx: usize,
    pub new_line: u64,
    pub kind: &'static str,
    pub signature: String,
    /// Whether this site is on an added diff line.
    pub is_added: bool,
    /// Whether the source line has no leading indentation.
    pub is_unindented: bool,
    pub scope: SymbolDefScope,
    pub owner: Option<String>,
    pub trait_name: Option<String>,
    pub owner_is_trait: bool,
    pub is_file_private: bool,
}

impl DefinitionSite {
    pub fn to_source_def(&self, name: &str) -> SourceSymbolDef {
        SourceSymbolDef {
            line: self.new_line,
            kind: self.kind,
            name: name.to_string(),
            scope: self.scope,
            owner: self.owner.clone(),
            trait_name: self.trait_name.clone(),
            owner_is_trait: self.owner_is_trait,
            is_file_private: self.is_file_private,
        }
    }
}

/// Symbol name to every place the diff defines it.
///
/// `diff_idx` is renumbered by whitespace filtering, so an index built for one
/// `ignore_whitespace` mode must never be reused for the other.
pub type DefinitionIndex = HashMap<String, Vec<DefinitionSite>>;

/// A review-relevant source symbol visible in the diff and its production reference files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolOutline {
    pub file_index: usize,
    pub diff_idx: usize,
    pub new_line: u64,
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
    /// Number of distinct non-test files that reference this symbol.
    pub fan_in: usize,
}

struct OutlineCandidate {
    item: SymbolOutline,
    is_added: bool,
}

pub(super) struct ScannedDiffLine<'a> {
    pub(super) diff_idx: usize,
    pub(super) new_line: u64,
    pub(super) is_added: bool,
    pub(super) content: &'a str,
}

struct ScannedReference {
    site: ReferenceSite,
    usage: SourceSymbolUsage,
}

/// Collect definitions from the new side of every hunk in the diff.
///
/// Sites land in file order and then in diff order, which is what makes the
/// candidate popup deterministic.
pub fn build_definition_index(files: &[DiffFile], ignore_whitespace: bool) -> DefinitionIndex {
    let mut index: DefinitionIndex = HashMap::new();

    for (file_index, file) in files.iter().enumerate() {
        let Some(lang) = lang_for_path(&file.path) else {
            continue;
        };
        let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
        for hunk_lines in collect_hunk_new_lines(&hunks) {
            let mut lex_state = HunkLexState::for_hunk(
                lang,
                &hunk_lines.iter().map(|l| l.content).collect::<Vec<_>>(),
            );
            let mut owners = OwnerStack::default();

            for (pos, line) in hunk_lines.iter().enumerate() {
                let code_tokens = lex_code_tokens(lang, line.content, &mut lex_state);
                if code_tokens.is_empty() {
                    continue;
                }
                owners.pop_for_line(line.content);
                let enclosing = owners.current();
                let in_mod_tests = owners.in_mod_tests();

                if let Some((kind, name)) = definition_in_line(&file.path, line.content) {
                    let follow_up: Vec<&str> = hunk_lines[pos + 1..]
                        .iter()
                        .take(6)
                        .map(|l| l.content)
                        .collect();
                    let mut def = fallback_definition_info(
                        &file.path,
                        line.new_line,
                        line.content,
                        kind,
                        &name,
                        enclosing,
                        &follow_up,
                    );
                    def.is_file_private |= in_mod_tests;
                    index.entry(name).or_default().push(DefinitionSite {
                        file_index,
                        diff_idx: line.diff_idx,
                        new_line: line.new_line,
                        kind,
                        signature: line.content.trim().to_string(),
                        is_added: line.is_added,
                        is_unindented: line.content == line.content.trim_start(),
                        scope: def.scope,
                        owner: def.owner,
                        trait_name: def.trait_name,
                        owner_is_trait: def.owner_is_trait,
                        is_file_private: def.is_file_private,
                    });
                }

                owners.maybe_push(lang, line.content);
            }
        }
    }

    index
}

/// Build the review-oriented symbol-level outline shown before reading the full diff.
pub fn build_symbol_outline(files: &[DiffFile], ignore_whitespace: bool) -> Vec<SymbolOutline> {
    let index = build_definition_index(files, ignore_whitespace);
    let references = build_scanned_reference_index(files, ignore_whitespace);

    let mut outline: Vec<OutlineCandidate> = index
        .into_iter()
        .flat_map(|(name, sites)| {
            let name_references = references.get(&name);
            let definition_locations: Vec<_> = sites
                .iter()
                .map(|site| (site.file_index, site.diff_idx))
                .collect();
            sites.into_iter().filter_map(move |site| {
                if !is_review_symbol(&site) {
                    return None;
                }
                let def_path = files.get(site.file_index).map(|f| f.path.as_str())?;
                let def = site.to_source_def(&name);
                let fan_in = name_references.map_or(0, |refs| {
                    let mut reference_files = HashSet::new();
                    refs.iter()
                        .filter(|reference| {
                            reference.site.file_index != site.file_index
                                && files
                                    .get(reference.site.file_index)
                                    .is_some_and(|file| !file.is_test)
                        })
                        .filter(|reference| {
                            !definition_locations
                                .contains(&(reference.site.file_index, reference.site.diff_idx))
                        })
                        .filter(|reference| {
                            files.get(reference.site.file_index).is_some_and(|file| {
                                is_usage_compatible_with_def(
                                    def_path,
                                    &def,
                                    &file.path,
                                    &reference.usage,
                                )
                            })
                        })
                        .for_each(|reference| {
                            reference_files.insert(reference.site.file_index);
                        });
                    reference_files.len()
                });
                Some(OutlineCandidate {
                    item: SymbolOutline {
                        file_index: site.file_index,
                        diff_idx: site.diff_idx,
                        new_line: site.new_line,
                        kind: site.kind,
                        name: name.clone(),
                        signature: site.signature,
                        fan_in,
                    },
                    is_added: site.is_added,
                })
            })
        })
        .collect();

    let mut file_ranking: HashMap<usize, (usize, bool, bool)> = HashMap::new();
    for candidate in &outline {
        let is_test = files
            .get(candidate.item.file_index)
            .is_some_and(|file| file.is_test);
        let ranking = file_ranking
            .entry(candidate.item.file_index)
            .or_insert((0, is_test, false));
        ranking.0 = ranking.0.max(candidate.item.fan_in);
        ranking.2 |= candidate.is_added;
    }

    outline.sort_by(|left, right| {
        let (left_max_fan_in, left_is_test, left_has_added) = file_ranking[&left.item.file_index];
        let (right_max_fan_in, right_is_test, right_has_added) =
            file_ranking[&right.item.file_index];
        right_max_fan_in
            .cmp(&left_max_fan_in)
            .then_with(|| left_is_test.cmp(&right_is_test))
            .then_with(|| right_has_added.cmp(&left_has_added))
            .then_with(|| right.item.fan_in.cmp(&left.item.fan_in))
            .then_with(|| right.is_added.cmp(&left.is_added))
            .then_with(|| {
                (left.item.file_index, left.item.diff_idx, &left.item.name).cmp(&(
                    right.item.file_index,
                    right.item.diff_idx,
                    &right.item.name,
                ))
            })
    });
    outline
        .into_iter()
        .map(|candidate| candidate.item)
        .collect()
}

/// Keep declarations that help a reviewer navigate a changed implementation.
///
/// Bindings are useful only when they are added and unindented, which is a
/// conservative source-level proxy for changed file-scope declarations in the
/// diff-only parser.
fn is_review_symbol(site: &DefinitionSite) -> bool {
    matches!(
        site.kind,
        "fn" | "func"
            | "function"
            | "def"
            | "fun"
            | "method"
            | "class"
            | "struct"
            | "enum"
            | "trait"
            | "interface"
            | "protocol"
            | "type"
            | "typealias"
            | "extension"
            | "actor"
            | "object"
            | "mod"
            | "macro_rules!"
    ) || (site.is_added && site.is_unindented)
}

/// Where a diff line mentions a symbol, declaration or usage alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceSite {
    pub file_index: usize,
    pub diff_idx: usize,
    pub new_line: u64,
}

fn build_scanned_reference_index(
    files: &[DiffFile],
    ignore_whitespace: bool,
) -> HashMap<String, Vec<ScannedReference>> {
    let mut index: HashMap<String, Vec<ScannedReference>> = HashMap::new();

    for (file_index, file) in files.iter().enumerate() {
        let Some(lang) = lang_for_path(&file.path) else {
            continue;
        };
        let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
        for hunk_lines in collect_hunk_new_lines(&hunks) {
            let mut lex_state = HunkLexState::for_hunk(
                lang,
                &hunk_lines.iter().map(|l| l.content).collect::<Vec<_>>(),
            );
            let mut owners = OwnerStack::default();

            for line in &hunk_lines {
                let code_tokens = lex_code_tokens(lang, line.content, &mut lex_state);
                if code_tokens.is_empty() {
                    continue;
                }
                owners.pop_for_line(line.content);
                let enclosing_owner = owners.current().map(|e| e.owner.as_str());
                let def_name = definition_in_line(&file.path, line.content).map(|(_, name)| name);

                for usage in usages_from_tokens(
                    lang,
                    line.new_line,
                    &code_tokens,
                    enclosing_owner,
                    def_name.as_deref(),
                ) {
                    index
                        .entry(usage.name.clone())
                        .or_default()
                        .push(ScannedReference {
                            site: ReferenceSite {
                                file_index,
                                diff_idx: line.diff_idx,
                                new_line: line.new_line,
                            },
                            usage,
                        });
                }

                owners.maybe_push(lang, line.content);
            }
        }
    }

    index
}

/// Find every line in the diff that mentions `symbol` in code (skipping
/// comments, strings, field labels, named arguments, and local bindings).
pub fn find_references(
    files: &[DiffFile],
    ignore_whitespace: bool,
    symbol: &str,
) -> Vec<ReferenceSite> {
    let mut out = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    if let Some(refs) = build_scanned_reference_index(files, ignore_whitespace).remove(symbol) {
        for item in refs {
            if seen.insert((item.site.file_index, item.site.diff_idx)) {
                out.push(item.site);
            }
        }
    }
    out
}

/// Find diff lines that reference `def` (respecting language, syntactic role,
/// receiver/type owner, local shadowing, and optional AST analysis).
pub fn find_compatible_references(
    files: &[DiffFile],
    ignore_whitespace: bool,
    def_path: &str,
    def: &SourceSymbolDef,
    source_root: Option<&Path>,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Vec<ReferenceSite> {
    let Some(target_lang) = lang_for_path(def_path) else {
        return Vec::new();
    };
    let mut ast_cache = SourceAnalysisCache::new(source_root, analyzer);
    let mut out = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();

    for (file_index, file) in files.iter().enumerate() {
        if lang_for_path(&file.path) != Some(target_lang) {
            continue;
        }
        if def.is_file_private && file.path != def_path {
            continue;
        }
        if target_lang == Lang::Go
            && def.scope == SymbolDefScope::TopLevel
            && def.name.starts_with(char::is_lowercase)
            && !same_directory(def_path, &file.path)
        {
            continue;
        }

        let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
        let hunk_groups = collect_hunk_new_lines(&hunks);
        // Fast path: skip files whose diff text never mentions the symbol name.
        if !hunk_groups
            .iter()
            .flatten()
            .any(|line| line.content.contains(def.name.as_str()))
        {
            continue;
        }

        for hunk_lines in hunk_groups {
            let mut lex_state = HunkLexState::for_hunk(
                target_lang,
                &hunk_lines.iter().map(|l| l.content).collect::<Vec<_>>(),
            );
            let mut owners = OwnerStack::default();

            for (pos, line) in hunk_lines.iter().enumerate() {
                let code_tokens = lex_code_tokens(target_lang, line.content, &mut lex_state);
                if code_tokens.is_empty() {
                    continue;
                }
                owners.pop_for_line(line.content);
                let enclosing = owners.current();

                if !line.content.contains(def.name.as_str()) {
                    owners.maybe_push(target_lang, line.content);
                    continue;
                }

                // Check whether this line itself declares a symbol of the same name.
                let line_def = definition_in_line(&file.path, line.content);
                if let Some((other_kind, ref other_name)) = line_def
                    && other_name == &def.name
                {
                    let follow_up: Vec<&str> = hunk_lines[pos + 1..]
                        .iter()
                        .take(6)
                        .map(|l| l.content)
                        .collect();
                    let other_def = ast_cache
                        .definition_at(&file.path, line.new_line, line.content, other_name)
                        .unwrap_or_else(|| {
                            fallback_definition_info(
                                &file.path,
                                line.new_line,
                                line.content,
                                other_kind,
                                other_name,
                                enclosing,
                                &follow_up,
                            )
                        });
                    if is_def_compatible_with_def(def_path, def, &file.path, &other_def)
                        && seen.insert((file_index, line.diff_idx))
                    {
                        out.push(ReferenceSite {
                            file_index,
                            diff_idx: line.diff_idx,
                            new_line: line.new_line,
                        });
                    }
                    owners.maybe_push(target_lang, line.content);
                    continue;
                }

                // Prefer AST usages when the on-disk file matches this diff line.
                let ast_usages = ast_cache.usages_at(&file.path, line.new_line, line.content);
                let matched = if let Some(usages) = ast_usages {
                    usages.iter().any(|usage| {
                        usage.name == def.name
                            && is_usage_compatible_with_def(def_path, def, &file.path, usage)
                    })
                } else {
                    let enclosing_owner = enclosing.map(|e| e.owner.as_str());
                    usages_from_tokens(
                        target_lang,
                        line.new_line,
                        &code_tokens,
                        enclosing_owner,
                        None,
                    )
                    .iter()
                    .any(|usage| {
                        usage.name == def.name
                            && is_usage_compatible_with_def(def_path, def, &file.path, usage)
                    })
                };

                if matched && seen.insert((file_index, line.diff_idx)) {
                    out.push(ReferenceSite {
                        file_index,
                        diff_idx: line.diff_idx,
                        new_line: line.new_line,
                    });
                }

                owners.maybe_push(target_lang, line.content);
            }
        }
    }

    out
}

/// Infer file dependencies from symbols whose definition is unique in the diff.
///
/// This deliberately skips ambiguous names: a bare identifier does not carry
/// enough namespace information to distinguish two same-named definitions.
/// The result is a supplement to import parsing, not a replacement for it.
pub fn symbol_dependency_edges(files: &[DiffFile], ignore_whitespace: bool) -> Vec<(usize, usize)> {
    let definitions = build_definition_index(files, ignore_whitespace);
    let references = build_scanned_reference_index(files, ignore_whitespace);
    let mut edges = std::collections::HashSet::new();

    for (name, sites) in definitions {
        let mut definition_files: Vec<usize> = sites.iter().map(|site| site.file_index).collect();
        definition_files.sort_unstable();
        definition_files.dedup();
        let [definition_file] = definition_files.as_slice() else {
            continue;
        };
        let Some(def_path) = files.get(*definition_file).map(|f| f.path.as_str()) else {
            continue;
        };
        let defs: Vec<SourceSymbolDef> = sites.iter().map(|s| s.to_source_def(&name)).collect();

        for reference in references.get(&name).into_iter().flatten() {
            if reference.site.file_index != *definition_file
                && let Some(ref_file) = files.get(reference.site.file_index)
                && defs.iter().any(|def| {
                    is_usage_compatible_with_def(def_path, def, &ref_file.path, &reference.usage)
                })
            {
                edges.insert((reference.site.file_index, *definition_file));
            }
        }
    }

    let mut edges: Vec<_> = edges.into_iter().collect();
    edges.sort_unstable();
    edges
}

pub(super) struct SourceAnalysisCache<'a> {
    root: Option<&'a Path>,
    analyzer: Option<&'a dyn SourceAnalyzer>,
    files: HashMap<String, Option<(Vec<String>, FileSymbolAnalysis)>>,
}

impl<'a> SourceAnalysisCache<'a> {
    pub(super) fn new(root: Option<&'a Path>, analyzer: Option<&'a dyn SourceAnalyzer>) -> Self {
        Self {
            root,
            analyzer,
            files: HashMap::new(),
        }
    }

    fn load(&mut self, path: &str) -> Option<&(Vec<String>, FileSymbolAnalysis)> {
        let (root, analyzer) = (self.root?, self.analyzer?);
        if !self.files.contains_key(path) {
            let entry = crate::local::read_file_content(root, path).and_then(|source| {
                let analysis = analyzer.file_symbols(path, &source)?;
                let lines: Vec<String> = source.lines().map(str::to_string).collect();
                Some((lines, analysis))
            });
            self.files.insert(path.to_string(), entry);
        }
        self.files.get(path)?.as_ref()
    }

    fn line_matches(lines: &[String], line_no: u64, diff_content: &str) -> bool {
        let Some(idx) = line_no.checked_sub(1).map(|n| n as usize) else {
            return false;
        };
        lines
            .get(idx)
            .is_some_and(|disk| disk.trim() == diff_content.trim())
    }

    fn definition_at(
        &mut self,
        path: &str,
        line_no: u64,
        diff_content: &str,
        name: &str,
    ) -> Option<SourceSymbolDef> {
        let (lines, analysis) = self.load(path)?;
        if !Self::line_matches(lines, line_no, diff_content) {
            return None;
        }
        analysis
            .definitions
            .iter()
            .find(|def| def.line == line_no && def.name == name)
            .cloned()
    }

    fn usages_at(
        &mut self,
        path: &str,
        line_no: u64,
        diff_content: &str,
    ) -> Option<Vec<SourceSymbolUsage>> {
        let (lines, analysis) = self.load(path)?;
        if !Self::line_matches(lines, line_no, diff_content) {
            return None;
        }
        Some(
            analysis
                .usages
                .iter()
                .filter(|u| u.line == line_no)
                .cloned()
                .collect(),
        )
    }
}

pub(super) fn collect_hunk_new_lines<'a>(
    hunks: &'a [crate::types::DiffHunk],
) -> Vec<Vec<ScannedDiffLine<'a>>> {
    let mut groups: Vec<Vec<ScannedDiffLine<'a>>> = Vec::new();
    let mut current: Vec<ScannedDiffLine<'a>> = Vec::new();

    for item in walk_diff(hunks) {
        match item.kind {
            DiffWalkKind::HunkHeader { .. } => {
                if !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                }
            }
            DiffWalkKind::Line(DiffLine::Context(content)) => {
                current.push(ScannedDiffLine {
                    diff_idx: item.diff_idx,
                    new_line: item.new_line,
                    is_added: false,
                    content,
                });
            }
            DiffWalkKind::Line(DiffLine::Added(content)) => {
                current.push(ScannedDiffLine {
                    diff_idx: item.diff_idx,
                    new_line: item.new_line,
                    is_added: true,
                    content,
                });
            }
            DiffWalkKind::Line(DiffLine::Removed(_) | DiffLine::Header(_)) => {}
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn rust_definitions_are_recognized_through_modifiers() {
        assert_eq!(
            definition_in_line("src/a.rs", "pub async fn foo(&self) -> u8 {"),
            Some(("fn", "foo".to_string()))
        );
        assert_eq!(
            definition_in_line("src/a.rs", "    pub(crate) struct Bar {"),
            Some(("struct", "Bar".to_string()))
        );
        assert_eq!(
            definition_in_line("src/a.rs", "pub trait Baz: Sized {"),
            Some(("trait", "Baz".to_string()))
        );
    }

    /// `static` and `const` are both keywords and modifiers; the keyword table
    /// has to win or the name is never reached.
    #[test]
    fn rust_keywords_that_are_also_modifiers_still_yield_a_name() {
        assert_eq!(
            definition_in_line("src/a.rs", "pub static FOO: u8 = 1;"),
            Some(("static", "FOO".to_string()))
        );
        assert_eq!(
            definition_in_line("src/a.rs", "pub const BAR: u8 = 1;"),
            Some(("const", "BAR".to_string()))
        );
    }

    #[test]
    fn go_methods_skip_the_receiver() {
        assert_eq!(
            definition_in_line("main.go", "func (s *Server) Serve(addr string) error {"),
            Some(("func", "Serve".to_string()))
        );
        assert_eq!(
            definition_in_line("main.go", "func Handle(w http.ResponseWriter) {"),
            Some(("func", "Handle".to_string()))
        );
        assert_eq!(
            definition_in_line("main.go", "type Server struct {"),
            Some(("type", "Server".to_string()))
        );
    }

    #[test]
    fn typescript_and_python_definitions_are_recognized() {
        assert_eq!(
            definition_in_line("app/index.ts", "export default class Baz extends Qux {"),
            Some(("class", "Baz".to_string()))
        );
        assert_eq!(
            definition_in_line("app/index.ts", "export const handler = async () => {"),
            Some(("const", "handler".to_string()))
        );
        assert_eq!(
            definition_in_line("app/main.py", "    async def qux(self, n):"),
            Some(("def", "qux".to_string()))
        );
    }

    #[test]
    fn swift_and_kotlin_definitions_are_recognized() {
        assert!(is_supported_path("Sources/App.swift"));
        assert!(is_supported_path("app/Main.kt"));
        assert!(is_supported_path("build.gradle.kts"));
        assert_eq!(
            definition_in_line("Sources/App.swift", "public struct User: Codable {"),
            Some(("struct", "User".to_string()))
        );
        assert_eq!(
            definition_in_line(
                "Sources/App.swift",
                "private func loadUser() async throws {"
            ),
            Some(("func", "loadUser".to_string()))
        );
        assert_eq!(
            definition_in_line("Sources/App.swift", "class func makeUser() -> User {"),
            Some(("func", "makeUser".to_string()))
        );
        assert_eq!(
            definition_in_line("app/Main.kt", "internal data class User(val id: String) {"),
            Some(("class", "User".to_string()))
        );
        assert_eq!(
            definition_in_line("app/Main.kt", "suspend fun loadUser(id: String): User {"),
            Some(("fun", "loadUser".to_string()))
        );
    }

    #[test]
    fn typescript_class_methods_are_recognized_without_a_keyword() {
        assert_eq!(
            definition_in_line("app/a.ts", "  async handleClick(event: Event) {"),
            Some(("method", "handleClick".to_string()))
        );
        assert_eq!(
            definition_in_line("app/a.ts", "  private static build(opts) {"),
            Some(("method", "build".to_string()))
        );
    }

    #[test]
    fn typescript_control_flow_and_calls_are_not_methods() {
        assert_eq!(definition_in_line("app/a.ts", "  if (ready) {"), None);
        assert_eq!(definition_in_line("app/a.ts", "  render(el);"), None);
        assert_eq!(definition_in_line("app/a.ts", "  render (el) {"), None);
    }

    #[test]
    fn call_sites_comments_and_unknown_languages_are_not_definitions() {
        assert_eq!(definition_in_line("src/a.rs", "    foo(bar);"), None);
        assert_eq!(definition_in_line("src/a.rs", "    // fn foo() {}"), None);
        assert_eq!(definition_in_line("src/a.rs", ""), None);
        assert_eq!(definition_in_line("README.md", "fn foo() {}"), None);
    }

    #[test]
    fn index_collects_definitions_from_added_and_context_lines() {
        let patch = "@@ -1,3 +1,4 @@\n fn untouched() {}\n+fn added() {}\n-fn dropped() {}\n     call_site();\n";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];
        let index = build_definition_index(&files, false);

        assert!(index.contains_key("untouched"));
        assert!(index.contains_key("added"));
        assert!(
            !index.contains_key("dropped"),
            "removed lines are old code, not a jump target"
        );
        assert!(!index.contains_key("call_site"));

        let site = &index["added"][0];
        assert_eq!(site.file_index, 0);
        assert_eq!(site.kind, "fn");
        assert_eq!(site.new_line, 2);
        assert_eq!(site.signature, "fn added() {}");
        assert!(site.is_added);
        assert!(site.is_unindented);
    }

    #[test]
    fn symbol_outline_keeps_signatures_and_ignores_test_references() {
        let files = vec![
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,2 +1,7 @@\n fn helper() {}\n+fn caller() {\n+    helper();\n+}\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "tests/a_test.rs",
                "@@ -1,1 +1,2 @@\n context\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/consumer.rs",
                "@@ -1,1 +1,2 @@\n context\n+helper();\n",
                "modified",
            ),
        ];

        let outline = build_symbol_outline(&files, false);

        assert_eq!(outline.len(), 2);
        assert_eq!(outline[0].name, "helper");
        assert_eq!(outline[0].signature, "fn helper() {}");
        assert_eq!(outline[0].fan_in, 1);
        assert_eq!(outline[1].name, "caller");
        assert_eq!(outline[1].signature, "fn caller() {");
        assert_eq!(outline[1].fan_in, 0);
    }

    #[test]
    fn symbol_outline_excludes_local_bindings_but_keeps_structural_symbols() {
        let files = vec![DiffFile::from_patch(
            "src/collector.kt",
            "@@ -1,3 +1,6 @@\n class Collector {\n-    private val previous = 0\n+    private val result = 1\n+    fun collect() {\n+        val now = 2\n+    }\n }\n",
            "modified",
        )];

        let outline = build_symbol_outline(&files, false);
        let names: Vec<_> = outline.iter().map(|item| item.name.as_str()).collect();

        assert!(names.contains(&"Collector"));
        assert!(names.contains(&"collect"));
        assert!(!names.contains(&"previous"));
        assert!(!names.contains(&"result"));
        assert!(!names.contains(&"now"));
    }

    #[test]
    fn symbol_outline_keeps_unindented_bindings_as_review_symbols() {
        let files = vec![DiffFile::from_patch(
            "src/config.ts",
            "@@ -1,1 +1,4 @@\n const EXISTING = 2;\n+const MAX_RETRIES = 3;\n+function run() {\n+    return MAX_RETRIES;\n+}\n",
            "modified",
        )];

        let outline = build_symbol_outline(&files, false);
        let names: Vec<_> = outline.iter().map(|item| item.name.as_str()).collect();

        assert!(names.contains(&"MAX_RETRIES"));
        assert!(names.contains(&"run"));
        assert!(!names.contains(&"EXISTING"));
    }

    #[test]
    fn symbol_outline_counts_distinct_external_production_files() {
        let files = vec![
            DiffFile::from_patch(
                "src/helper.rs",
                "@@ -1,1 +1,2 @@\n+pub fn helper() {}\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/consumer.rs",
                "@@ -1,1 +1,3 @@\n+helper();\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch("src/other.rs", "@@ -1,1 +1,2 @@\n+helper();\n", "modified"),
        ];

        let outline = build_symbol_outline(&files, false);
        let helper = outline
            .iter()
            .find(|item| item.name == "helper")
            .expect("the helper definition should be listed");

        assert_eq!(helper.fan_in, 2);
    }

    #[test]
    fn symbol_outline_sorts_by_external_reference_file_count_descending() {
        let files = vec![
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,1 +1,3 @@\n+fn less_used() {}\n+fn more_used() {}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/b.rs",
                "@@ -1,1 +1,4 @@\n+less_used();\n+more_used();\n+more_used();\n",
                "modified",
            ),
            DiffFile::from_patch("src/c.rs", "@@ -1,1 +1,2 @@\n+more_used();\n", "modified"),
        ];

        let outline = build_symbol_outline(&files, false);

        assert_eq!(
            outline
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["more_used", "less_used"]
        );
        assert_eq!(
            outline.iter().map(|item| item.fan_in).collect::<Vec<_>>(),
            [2, 1]
        );
    }

    #[test]
    fn symbol_outline_prefers_production_symbols_when_reference_counts_tie() {
        let files = vec![
            DiffFile::from_patch(
                "tests/a_test.rs",
                "@@ -1,1 +1,2 @@\n+fn test_helper() {}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,1 +1,2 @@\n+fn production() {}\n",
                "modified",
            ),
        ];

        let outline = build_symbol_outline(&files, false);

        assert_eq!(
            outline
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["production", "test_helper"]
        );
    }

    #[test]
    fn symbol_outline_keeps_each_file_contiguous_when_sorting_by_references() {
        let files = vec![
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,1 +1,8 @@\n+fn a_low() {}\n+a_low();\n+fn a_high() {}\n+a_high();\n+a_high();\n+a_high();\n+a_high();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/b.rs",
                "@@ -1,1 +1,4 @@\n+fn b_mid() {}\n+b_mid();\n+b_mid();\n",
                "modified",
            ),
        ];

        let outline = build_symbol_outline(&files, false);

        assert_eq!(
            outline
                .iter()
                .map(|item| item.file_index)
                .collect::<Vec<_>>(),
            [0, 0, 1]
        );
    }

    #[test]
    fn symbol_outline_excludes_definition_sites_from_external_reference_count() {
        let files = vec![
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,1 +1,2 @@\n+fn helper() {}\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/b.rs",
                "@@ -1,1 +1,2 @@\n+fn helper() {}\n+helper();\n",
                "modified",
            ),
        ];

        let outline = build_symbol_outline(&files, false);

        assert_eq!(outline.len(), 2);
        assert_eq!(outline[0].fan_in, 1);
        assert_eq!(outline[1].fan_in, 1);
    }

    #[test]
    fn symbol_dependency_edges_link_unique_cross_file_references() {
        let files = vec![
            DiffFile::from_patch(
                "src/app.rs",
                "@@ -1,1 +1,4 @@\n context\n+fn caller() {\n+    helper();\n+}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/helper.rs",
                "@@ -1,1 +1,2 @@\n context\n+pub fn helper() {}\n",
                "modified",
            ),
        ];

        assert_eq!(symbol_dependency_edges(&files, false), vec![(0, 1)]);
    }

    #[test]
    fn symbol_dependency_edges_skip_ambiguous_definitions() {
        let files = vec![
            DiffFile::from_patch(
                "src/app.rs",
                "@@ -1,1 +1,2 @@\n context\n+helper();\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/a.rs",
                "@@ -1,1 +1,2 @@\n context\n+pub fn helper() {}\n",
                "modified",
            ),
            DiffFile::from_patch(
                "src/b.rs",
                "@@ -1,1 +1,2 @@\n context\n+pub fn helper() {}\n",
                "modified",
            ),
        ];

        assert!(symbol_dependency_edges(&files, false).is_empty());
    }

    /// Whitespace filtering renumbers `diff_idx`; an index built in one mode is
    /// wrong in the other.
    #[test]
    fn index_diff_idx_depends_on_the_whitespace_mode() {
        // The whitespace-only pair vanishes in filtered mode; the real change
        // below it keeps the hunk alive so both indexes still see `after`.
        let patch = "@@ -1,5 +1,5 @@\n-fn target() {}  \n+fn target() {}\n fn after() {}\n-fn gone() {}\n+fn real() {}\n";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];

        let kept = build_definition_index(&files, false);
        let filtered = build_definition_index(&files, true);

        assert_ne!(
            kept["after"][0].diff_idx, filtered["after"][0].diff_idx,
            "the whitespace-only pair is dropped, shifting every later line"
        );
    }

    #[test]
    fn find_references_collects_declaration_and_usage_lines() {
        let patch = "@@ -1,3 +1,4 @@\n fn untouched() {}\n+fn added() {}\n-fn dropped() {}\n     added();\n";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];

        let sites = find_references(&files, false, "added");

        assert_eq!(
            sites.len(),
            2,
            "the declaration line and the call site both mention `added`"
        );
        assert_eq!(sites[0].new_line, 2, "the declaration line");
        assert_eq!(sites[1].new_line, 3, "the call site");
    }

    #[test]
    fn find_references_excludes_removed_lines() {
        let patch = "@@ -1,2 +1,1 @@\n-fn gone() {}\n gone_elsewhere();\n";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];

        let sites = find_references(&files, false, "gone");

        assert!(
            sites.is_empty(),
            "removed lines are old code, not references"
        );
    }

    #[test]
    fn find_references_skips_unknown_language_files() {
        let patch = "@@ -1,1 +1,2 @@\n context\n+helper mentioned here\n";
        let files = vec![DiffFile::from_patch("README.md", patch, "modified")];

        let sites = find_references(&files, false, "helper");

        assert!(sites.is_empty(), "unknown-language files are not scanned");
    }

    /// Whitespace filtering renumbers `diff_idx`; a site found in one mode is
    /// wrong in the other.
    #[test]
    fn find_references_diff_idx_depends_on_the_whitespace_mode() {
        let patch = "@@ -1,5 +1,5 @@\n-fn target() {}  \n+fn target() {}\n fn after() {}\n-fn gone() {}\n+    target();\n";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];

        let kept = find_references(&files, false, "target");
        let filtered = find_references(&files, true, "target");

        assert_ne!(
            kept.last().unwrap().diff_idx,
            filtered.last().unwrap().diff_idx,
            "the whitespace-only pair is dropped, shifting every later line"
        );
    }

    #[test]
    fn identifiers_keep_source_order_and_drop_keywords() {
        assert_eq!(
            identifiers_in_line("src/a.rs", "    let x = foo::bar(baz);"),
            vec!["foo".to_string(), "bar".to_string(), "baz".to_string()]
        );
    }

    #[test]
    fn identifiers_are_deduplicated_and_skip_single_characters() {
        assert_eq!(
            identifiers_in_line("src/a.rs", "        Vec::<T>::from(items, items)"),
            vec!["Vec".to_string(), "from".to_string(), "items".to_string()]
        );
    }

    #[test]
    fn identifiers_in_an_unknown_language_keep_everything_but_short_names() {
        assert_eq!(
            identifiers_in_line("notes.txt", "if let x = value"),
            vec!["if".to_string(), "let".to_string(), "value".to_string()]
        );
    }

    #[test]
    fn build_symbol_outline_respects_custom_is_test_flag() {
        let mut custom_test = DiffFile::from_patch(
            "qa/check.rs",
            "@@ -0,0 +1,2 @@\n+fn run_qa() {\n+    shared_api();\n",
            "added",
        );
        custom_test.is_test = true;
        let impl_file = DiffFile::from_patch(
            "src/api.rs",
            "@@ -0,0 +1,1 @@\n+pub fn shared_api() {}\n",
            "added",
        );

        let outline = build_symbol_outline(&[custom_test, impl_file], false);
        assert_eq!(outline[0].name, "shared_api");
        assert_eq!(outline[0].fan_in, 0);
        assert_eq!(outline[1].name, "run_qa");
    }

    #[test]
    fn find_workspace_definitions_finds_tracked_definitions_and_skips_call_sites() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("helper.rs"),
            "pub fn compute_total(x: usize) -> usize {\n    x + 1\n}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("caller.rs"),
            "fn run() {\n    let _ = compute_total(42);\n}\n",
        )
        .unwrap();

        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args(["add", "src/helper.rs", "src/caller.rs"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );

        let hits = find_workspace_definitions(dir.path(), &["compute_total".to_string()], 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "src/helper.rs");
        assert_eq!(hits[0].line, 1);
        assert_eq!(hits[0].kind, "fn");
        assert_eq!(hits[0].name, "compute_total");
    }

    #[test]
    fn identifiers_ignore_comments_strings_lifetimes_and_numbers() {
        assert_eq!(
            identifiers_in_line("src/a.rs", "    // calls helper and target"),
            Vec::<String>::new()
        );
        assert_eq!(
            identifiers_in_line("src/a.rs", r#"    let msg = "target helper"; // comment"#),
            Vec::<String>::new()
        );
        assert_eq!(
            identifiers_in_line(
                "src/a.rs",
                r##"    foo(r#"target"#, 0xff, 10usize, 'ctx);"##
            ),
            vec!["foo".to_string()]
        );
        assert_eq!(
            identifiers_in_line("src/a.rs", "    #[cfg(test)]"),
            Vec::<String>::new()
        );
        assert_eq!(
            identifiers_in_line(
                "app/a.ts",
                "  const msg = `hello ${target} fake_name`; // comment"
            ),
            vec!["target".to_string()]
        );
        assert_eq!(
            identifiers_in_line(
                "app/a.py",
                "    msg = f'hello {target} fake_name' # comment"
            ),
            vec!["target".to_string()]
        );
    }

    #[test]
    fn identifiers_ignore_field_labels_named_args_and_local_bindings() {
        assert_eq!(
            identifiers_in_line("src/a.rs", "    Foo { target: value, other }"),
            vec!["Foo".to_string(), "value".to_string(), "other".to_string()]
        );
        assert_eq!(
            identifiers_in_line("src/a.rs", "    let target = compute();"),
            vec!["compute".to_string()]
        );
        assert_eq!(
            identifiers_in_line("src/a.rs", "fn run(target: Config) -> Output {"),
            vec![
                "run".to_string(),
                "Config".to_string(),
                "Output".to_string()
            ]
        );
        assert_eq!(
            identifiers_in_line(
                "app/a.ts",
                "  return { target: value, ok: cond ? real_sym : fallback };"
            ),
            vec![
                "value".to_string(),
                "cond".to_string(),
                "real_sym".to_string(),
                "fallback".to_string()
            ]
        );
        assert_eq!(
            identifiers_in_line("app/a.py", "    run(target=value)"),
            vec!["run".to_string(), "value".to_string()]
        );
        assert_eq!(
            identifiers_in_line("Sources/App.swift", "    run(target: value)"),
            vec!["run".to_string(), "value".to_string()]
        );
        assert_eq!(
            identifiers_in_line("app/Main.kt", "    run(target = arg_val)"),
            vec!["run".to_string(), "arg_val".to_string()]
        );
    }

    #[test]
    fn indented_local_bindings_are_not_global_definitions() {
        assert_eq!(
            definition_in_line("app/a.ts", "  const result = compute();"),
            None
        );
        assert_eq!(definition_in_line("app/a.ts", "    let count = 0;"), None);
        assert_eq!(definition_in_line("main.go", "\tvar err error"), None);
        assert_eq!(
            definition_in_line("Sources/App.swift", "    let result = 1"),
            None
        );
        assert_eq!(
            definition_in_line("app/Main.kt", "    val result = 1"),
            None
        );
        assert_eq!(
            definition_in_line("app/a.ts", "export const handler = () => {"),
            Some(("const", "handler".to_string()))
        );
        assert_eq!(
            definition_in_line("app/a.ts", "const MAX_RETRIES = 3;"),
            Some(("const", "MAX_RETRIES".to_string()))
        );
    }

    #[test]
    fn find_references_ignores_comments_strings_and_multiline_block_comments() {
        let patch = "\
@@ -1,2 +1,9 @@
 fn target() {}
+/*
+ * target inside block comment
+ */
+    // target inside line comment
+    let s = \"target inside string\";
+    let target = 1;
+    Foo { target: 2 };
+    target();
";
        let files = vec![DiffFile::from_patch("src/a.rs", patch, "modified")];
        let sites = find_references(&files, false, "target");
        let lines: Vec<u64> = sites.iter().map(|s| s.new_line).collect();
        assert_eq!(lines, vec![1, 9]);
    }
}
