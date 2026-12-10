//! Definition and reference lookup over diff lines, refined with optional
//! AST analysis when a local checkout or worktree is available.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use crate::source::{
    FileSymbolAnalysis, SourceAnalyzer, SourceSymbolDef, SourceSymbolUsage, SymbolDefScope,
    SymbolUsageRole,
};
use crate::types::{DiffFile, DiffLine, DiffWalkKind, walk_diff};

/// A definition found in the local repository or worktree outside the PR diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDefinitionSite {
    pub path: String,
    pub line: u64,
    pub kind: &'static str,
    pub name: String,
    pub signature: String,
}

/// Search tracked repository files under `root` for definitions of `symbols`.
///
/// Uses `git grep -n -I --no-color -w -F` so `.gitignore` and binary files are
/// respected automatically, then filters hits through `definition_in_line`.
pub fn find_workspace_definitions(
    root: &Path,
    symbols: &[String],
    max_results: usize,
) -> Vec<WorkspaceDefinitionSite> {
    let usages: Vec<SourceSymbolUsage> = symbols
        .iter()
        .map(|name| SourceSymbolUsage {
            line: 0,
            name: name.clone(),
            role: SymbolUsageRole::Bare { is_call: false },
            qualifier: None,
            enclosing_owner: None,
            is_locally_bound: false,
            is_type_position: false,
        })
        .collect();
    find_workspace_definitions_inner(root, None, &usages, max_results, None)
}

/// Search tracked repository files under `root` for definitions compatible with
/// the syntactic usages found on the cursor line.
pub fn find_workspace_definitions_for_usages(
    root: &Path,
    cursor_path: &str,
    usages: &[SourceSymbolUsage],
    max_results: usize,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Vec<WorkspaceDefinitionSite> {
    find_workspace_definitions_inner(root, Some(cursor_path), usages, max_results, analyzer)
}

fn find_workspace_definitions_inner(
    root: &Path,
    cursor_path: Option<&str>,
    usages: &[SourceSymbolUsage],
    max_results: usize,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Vec<WorkspaceDefinitionSite> {
    if max_results == 0 || !root.exists() {
        return Vec::new();
    }
    let cursor_lang = cursor_path.and_then(lang_for_path);
    if cursor_path.is_some() && cursor_lang.is_none() {
        return Vec::new();
    }

    let mut query_symbols: Vec<&str> = Vec::new();
    let mut usages_by_name: HashMap<&str, Vec<&SourceSymbolUsage>> = HashMap::new();
    for usage in usages {
        if usage.name.len() < 2 {
            continue;
        }
        if usage.is_locally_bound
            && matches!(usage.role, SymbolUsageRole::Bare { .. })
            && !usage.is_type_position
        {
            continue;
        }
        if !query_symbols.contains(&usage.name.as_str()) {
            if query_symbols.len() >= 8 {
                continue;
            }
            query_symbols.push(usage.name.as_str());
        }
        usages_by_name
            .entry(usage.name.as_str())
            .or_default()
            .push(usage);
    }
    if query_symbols.is_empty() {
        return Vec::new();
    }

    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["grep", "-n", "-I", "--no-color", "-w", "-F"]);
    for sym in &query_symbols {
        cmd.arg("-e").arg(sym);
    }

    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let symbol_rank: HashMap<&str, usize> = query_symbols
        .iter()
        .enumerate()
        .map(|(idx, sym)| (*sym, idx))
        .collect();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut sites: Vec<WorkspaceDefinitionSite> = Vec::new();
    let mut seen: HashSet<(String, u64)> = HashSet::new();
    let mut ast_cache = SourceAnalysisCache::new(Some(root), analyzer);

    for raw_line in stdout.lines() {
        let Some((path, rest)) = raw_line.split_once(':') else {
            continue;
        };
        let Some(hit_lang) = lang_for_path(path) else {
            continue;
        };
        if let Some(expected_lang) = cursor_lang
            && hit_lang != expected_lang
        {
            continue;
        }
        let Some((line_str, content)) = rest.split_once(':') else {
            continue;
        };
        let Ok(line_no) = line_str.parse::<u64>() else {
            continue;
        };
        let Some((kind, name)) = definition_in_line(path, content) else {
            continue;
        };
        let Some(matching_usages) = usages_by_name.get(name.as_str()) else {
            continue;
        };
        if !seen.insert((path.to_string(), line_no)) {
            continue;
        }

        if let Some(usage_path) = cursor_path {
            let def = ast_cache
                .definition_at(path, line_no, content, &name)
                .unwrap_or_else(|| {
                    fallback_definition_info(path, line_no, content, kind, &name, None, &[])
                });
            let compatible = matching_usages
                .iter()
                .any(|usage| is_usage_compatible_with_def(path, &def, usage_path, usage));
            if !compatible {
                continue;
            }
        }

        sites.push(WorkspaceDefinitionSite {
            path: path.to_string(),
            line: line_no,
            kind,
            name,
            signature: content.trim().to_string(),
        });
    }

    sites.sort_by(|a, b| {
        let ra = symbol_rank
            .get(a.name.as_str())
            .copied()
            .unwrap_or(usize::MAX);
        let rb = symbol_rank
            .get(b.name.as_str())
            .copied()
            .unwrap_or(usize::MAX);
        ra.cmp(&rb)
            .then_with(|| {
                crate::types::is_test_file(&a.path).cmp(&crate::types::is_test_file(&b.path))
            })
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    sites.truncate(max_results);
    sites
}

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

struct ScannedDiffLine<'a> {
    diff_idx: usize,
    new_line: u64,
    is_added: bool,
    content: &'a str,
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

/// Extract syntactic symbol usages on the cursor line inside `file`.
///
/// Uses full-file AST analysis when `source_root` and `analyzer` are available
/// and the on-disk line matches `content`; otherwise uses hunk-aware diff lexing.
pub fn cursor_line_usages(
    file: &DiffFile,
    ignore_whitespace: bool,
    cursor_diff_idx: usize,
    cursor_new_line: Option<u64>,
    content: &str,
    source_root: Option<&Path>,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Vec<SourceSymbolUsage> {
    let Some(lang) = lang_for_path(&file.path) else {
        return Vec::new();
    };
    if let Some(new_line) = cursor_new_line {
        let mut ast_cache = SourceAnalysisCache::new(source_root, analyzer);
        if let Some(usages) = ast_cache.usages_at(&file.path, new_line, content) {
            return usages
                .into_iter()
                .filter(|u| u.name.len() >= 2 && !is_keyword(lang, &u.name))
                .collect();
        }
    }

    let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
    for hunk_lines in collect_hunk_new_lines(&hunks) {
        let mut lex_state = HunkLexState::for_hunk(
            lang,
            &hunk_lines.iter().map(|l| l.content).collect::<Vec<_>>(),
        );
        let mut owners = OwnerStack::default();

        for line in &hunk_lines {
            let code_tokens = lex_code_tokens(lang, line.content, &mut lex_state);
            if line.diff_idx == cursor_diff_idx {
                if code_tokens.is_empty() {
                    return Vec::new();
                }
                owners.pop_for_line(line.content);
                let enclosing_owner = owners.current().map(|e| e.owner.as_str());
                return usages_from_tokens(
                    lang,
                    line.new_line,
                    &code_tokens,
                    enclosing_owner,
                    None,
                );
            }
            if !code_tokens.is_empty() {
                owners.pop_for_line(line.content);
                owners.maybe_push(lang, line.content);
            }
        }
    }

    // Fallback (e.g. cursor is on a LEFT/removed line not in hunk new-lines).
    let mut lex_state = HunkLexState::default();
    let code_tokens = lex_code_tokens(lang, content, &mut lex_state);
    usages_from_tokens(lang, cursor_new_line.unwrap_or(0), &code_tokens, None, None)
}

/// Extract structural definition metadata for a definition line at `cursor_diff_idx`.
pub fn cursor_line_definition(
    file: &DiffFile,
    ignore_whitespace: bool,
    cursor_diff_idx: usize,
    cursor_new_line: Option<u64>,
    content: &str,
    source_root: Option<&Path>,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> Option<SourceSymbolDef> {
    let lang = lang_for_path(&file.path)?;
    let (kind, name) = definition_in_line(&file.path, content)?;

    if let Some(new_line) = cursor_new_line {
        let mut ast_cache = SourceAnalysisCache::new(source_root, analyzer);
        if let Some(def) = ast_cache.definition_at(&file.path, new_line, content, &name) {
            return Some(def);
        }
    }

    let hunks = crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace);
    for hunk_lines in collect_hunk_new_lines(&hunks) {
        let mut lex_state = HunkLexState::for_hunk(
            lang,
            &hunk_lines.iter().map(|l| l.content).collect::<Vec<_>>(),
        );
        let mut owners = OwnerStack::default();

        for (pos, line) in hunk_lines.iter().enumerate() {
            let code_tokens = lex_code_tokens(lang, line.content, &mut lex_state);
            if !code_tokens.is_empty() {
                owners.pop_for_line(line.content);
            }
            if line.diff_idx == cursor_diff_idx {
                let follow_up: Vec<&str> = hunk_lines[pos + 1..]
                    .iter()
                    .take(6)
                    .map(|l| l.content)
                    .collect();
                return Some(fallback_definition_info(
                    &file.path,
                    line.new_line,
                    line.content,
                    kind,
                    &name,
                    owners.current(),
                    &follow_up,
                ));
            }
            if !code_tokens.is_empty() {
                owners.maybe_push(lang, line.content);
            }
        }
    }

    Some(fallback_definition_info(
        &file.path,
        cursor_new_line.unwrap_or(0),
        content,
        kind,
        &name,
        None,
        &[],
    ))
}

/// Enrich a diff `DefinitionSite` with AST metadata when the on-disk file matches.
pub fn resolve_definition_info(
    files: &[DiffFile],
    site: &DefinitionSite,
    name: &str,
    source_root: Option<&Path>,
    analyzer: Option<&dyn SourceAnalyzer>,
) -> SourceSymbolDef {
    if let Some(file) = files.get(site.file_index) {
        let mut ast_cache = SourceAnalysisCache::new(source_root, analyzer);
        if let Some(def) = ast_cache.definition_at(&file.path, site.new_line, &site.signature, name)
        {
            return def;
        }
    }
    site.to_source_def(name)
}

/// Check whether `usage` in `usage_path` can genuinely reference `def` in `def_path`.
pub fn is_usage_compatible_with_def(
    def_path: &str,
    def: &SourceSymbolDef,
    usage_path: &str,
    usage: &SourceSymbolUsage,
) -> bool {
    let (Some(def_lang), Some(usage_lang)) = (lang_for_path(def_path), lang_for_path(usage_path))
    else {
        return false;
    };
    if def_lang != usage_lang {
        return false;
    }

    let same_file = def_path == usage_path;
    if def.is_file_private && !same_file {
        return false;
    }
    if usage.is_locally_bound
        && matches!(usage.role, SymbolUsageRole::Bare { .. })
        && !usage.is_type_position
    {
        return false;
    }
    if usage.is_type_position && !is_type_like_def_kind(def.kind) {
        return false;
    }
    if matches!(def.kind, "trait" | "interface" | "protocol")
        && matches!(usage.role, SymbolUsageRole::Bare { is_call: true })
    {
        return false;
    }

    match def_lang {
        Lang::Rust => match usage.role {
            SymbolUsageRole::Member { is_call: false } => false,
            SymbolUsageRole::Member { is_call: true } => {
                if def.kind != "fn" || def.scope != SymbolDefScope::Method {
                    return false;
                }
                if usage.qualifier.as_deref() == Some("self")
                    && !def.owner_is_trait
                    && let (Some(def_owner), Some(usage_owner)) =
                        (def.owner.as_deref(), usage.enclosing_owner.as_deref())
                {
                    return def_owner == usage_owner;
                }
                true
            }
            SymbolUsageRole::Bare { .. } => def.scope == SymbolDefScope::TopLevel,
            SymbolUsageRole::PathQualified { .. } => match usage.qualifier.as_deref() {
                Some("Self") => {
                    if def.scope == SymbolDefScope::TopLevel {
                        return false;
                    }
                    if !def.owner_is_trait
                        && let (Some(def_owner), Some(usage_owner)) =
                            (def.owner.as_deref(), usage.enclosing_owner.as_deref())
                    {
                        return def_owner == usage_owner;
                    }
                    true
                }
                Some(q) if is_type_like_qualifier(q) => {
                    if def.scope == SymbolDefScope::TopLevel {
                        return false;
                    }
                    if !def.owner_is_trait
                        && let Some(def_owner) = def.owner.as_deref()
                    {
                        return q == def_owner || def.trait_name.as_deref() == Some(q);
                    }
                    true
                }
                Some(_) => def.scope == SymbolDefScope::TopLevel,
                None => true,
            },
        },
        Lang::Go => {
            if def.scope == SymbolDefScope::TopLevel
                && def.name.starts_with(char::is_lowercase)
                && !same_directory(def_path, usage_path)
            {
                return false;
            }
            match def.scope {
                SymbolDefScope::Method => {
                    if matches!(usage.role, SymbolUsageRole::Bare { .. }) {
                        return false;
                    }
                    if let (Some(def_owner), Some(usage_owner)) =
                        (def.owner.as_deref(), usage.enclosing_owner.as_deref())
                    {
                        return def_owner == usage_owner;
                    }
                    true
                }
                SymbolDefScope::TopLevel => {
                    !(def.kind == "func"
                        && def.name.starts_with(char::is_lowercase)
                        && matches!(usage.role, SymbolUsageRole::Member { .. }))
                }
                SymbolDefScope::Associated => !matches!(usage.role, SymbolUsageRole::Bare { .. }),
            }
        }
        Lang::TsJs => {
            if matches!(def.kind, "interface" | "type")
                && matches!(usage.role, SymbolUsageRole::Member { is_call: true })
            {
                return false;
            }
            match def.scope {
                SymbolDefScope::Method => {
                    if matches!(usage.role, SymbolUsageRole::Bare { .. }) {
                        return false;
                    }
                    if usage.qualifier.as_deref() == Some("this")
                        && !def.owner_is_trait
                        && let (Some(def_owner), Some(usage_owner)) =
                            (def.owner.as_deref(), usage.enclosing_owner.as_deref())
                    {
                        return def_owner == usage_owner;
                    }
                    true
                }
                SymbolDefScope::Associated => {
                    if matches!(usage.role, SymbolUsageRole::Bare { .. }) {
                        return false;
                    }
                    if let Some(q) = usage.qualifier.as_deref()
                        && is_type_like_qualifier(q)
                        && !def.owner_is_trait
                        && let Some(def_owner) = def.owner.as_deref()
                    {
                        return q == def_owner;
                    }
                    true
                }
                SymbolDefScope::TopLevel => true,
            }
        }
        Lang::Python => match def.scope {
            SymbolDefScope::Method => {
                if matches!(usage.role, SymbolUsageRole::Bare { .. }) {
                    return false;
                }
                if matches!(usage.qualifier.as_deref(), Some("self" | "cls"))
                    && let (Some(def_owner), Some(usage_owner)) =
                        (def.owner.as_deref(), usage.enclosing_owner.as_deref())
                {
                    return def_owner == usage_owner;
                }
                true
            }
            SymbolDefScope::TopLevel | SymbolDefScope::Associated => true,
        },
        Lang::Swift | Lang::Kotlin => {
            !(def.scope == SymbolDefScope::TopLevel
                && matches!(def.kind, "func" | "fun")
                && matches!(usage.role, SymbolUsageRole::Member { .. })
                && usage
                    .qualifier
                    .as_deref()
                    .is_some_and(|q| q.starts_with(char::is_lowercase)))
        }
    }
}

/// Check whether another declaration `other` can be considered the same/related
/// symbol as `def` (e.g. a trait method and its `impl Trait for Type` method).
pub fn is_def_compatible_with_def(
    def_path: &str,
    def: &SourceSymbolDef,
    other_path: &str,
    other: &SourceSymbolDef,
) -> bool {
    if lang_for_path(def_path) != lang_for_path(other_path) {
        return false;
    }
    if def.is_file_private && def_path != other_path {
        return false;
    }
    if other.is_file_private && def_path != other_path {
        return false;
    }
    if def.scope != other.scope {
        return false;
    }
    if def.owner_is_trait {
        // Trait method matches its impls (when trait_name matches or unknown).
        if let (Some(trait_owner), Some(other_trait)) =
            (def.owner.as_deref(), other.trait_name.as_deref())
        {
            return trait_owner == other_trait;
        }
        return true;
    }
    if other.owner_is_trait {
        if let (Some(def_trait), Some(other_owner)) =
            (def.trait_name.as_deref(), other.owner.as_deref())
        {
            return def_trait == other_owner;
        }
        return false;
    }
    match (def.owner.as_deref(), other.owner.as_deref()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => def_path == other_path && def.line == other.line,
        _ => false,
    }
}

fn is_type_like_def_kind(kind: &str) -> bool {
    matches!(
        kind,
        "struct"
            | "enum"
            | "trait"
            | "type"
            | "class"
            | "interface"
            | "protocol"
            | "typealias"
            | "extension"
            | "actor"
            | "object"
            | "mod"
    )
}

fn is_type_like_qualifier(q: &str) -> bool {
    q.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

fn same_directory(a: &str, b: &str) -> bool {
    let dir_a = a.rsplit_once('/').map_or("", |(d, _)| d);
    let dir_b = b.rsplit_once('/').map_or("", |(d, _)| d);
    dir_a == dir_b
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

struct SourceAnalysisCache<'a> {
    root: Option<&'a Path>,
    analyzer: Option<&'a dyn SourceAnalyzer>,
    files: HashMap<String, Option<(Vec<String>, FileSymbolAnalysis)>>,
}

impl<'a> SourceAnalysisCache<'a> {
    fn new(root: Option<&'a Path>, analyzer: Option<&'a dyn SourceAnalyzer>) -> Self {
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

fn collect_hunk_new_lines<'a>(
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

/// Languages whose definition syntax we recognize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Go,
    TsJs,
    Python,
    Swift,
    Kotlin,
}

fn lang_for_path(path: &str) -> Option<Lang> {
    match path.rsplit('.').next()? {
        "rs" => Some(Lang::Rust),
        "go" => Some(Lang::Go),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some(Lang::TsJs),
        "py" => Some(Lang::Python),
        "swift" => Some(Lang::Swift),
        "kt" | "kts" => Some(Lang::Kotlin),
        _ => None,
    }
}

/// Whether the file extension has a definition parser.
pub fn is_supported_path(path: &str) -> bool {
    lang_for_path(path).is_some()
}

/// Leading tokens that introduce a named definition.
fn definition_keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => &[
            "fn",
            "struct",
            "enum",
            "trait",
            "type",
            "const",
            "static",
            "mod",
            "macro_rules!",
        ],
        Lang::Go => &["func", "type", "const", "var"],
        Lang::TsJs => &[
            "function",
            "class",
            "interface",
            "type",
            "enum",
            "const",
            "let",
        ],
        Lang::Python => &["def", "class"],
        Lang::Swift => &[
            "func",
            "class",
            "struct",
            "enum",
            "protocol",
            "typealias",
            "extension",
            "actor",
            "let",
            "var",
        ],
        Lang::Kotlin => &[
            "fun",
            "class",
            "object",
            "interface",
            "typealias",
            "val",
            "var",
        ],
    }
}

/// Tokens that may precede a definition keyword.
///
/// Checked only after the keyword table misses, so words appearing in both
/// tables (`static`, `const`, `type`) still resolve as definitions.
fn is_modifier(lang: Lang, token: &str) -> bool {
    match lang {
        Lang::Rust => {
            matches!(token, "pub" | "async" | "unsafe" | "extern" | "default")
                || token.starts_with("pub(")
        }
        Lang::Go => false,
        Lang::TsJs => matches!(
            token,
            "export"
                | "default"
                | "declare"
                | "abstract"
                | "async"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "readonly"
        ),
        Lang::Python => token == "async",
        Lang::Swift => matches!(
            token,
            "public"
                | "private"
                | "fileprivate"
                | "internal"
                | "open"
                | "final"
                | "static"
                | "class"
                | "mutating"
                | "nonmutating"
                | "override"
                | "required"
                | "convenience"
                | "indirect"
                | "async"
                | "throws"
                | "rethrows"
                | "nonisolated"
        ),
        Lang::Kotlin => matches!(
            token,
            "public"
                | "private"
                | "protected"
                | "internal"
                | "open"
                | "final"
                | "abstract"
                | "sealed"
                | "data"
                | "value"
                | "inline"
                | "infix"
                | "operator"
                | "suspend"
                | "tailrec"
                | "external"
                | "expect"
                | "actual"
                | "companion"
                | "enum"
        ),
    }
}

/// Words that are never a symbol worth looking up.
fn is_keyword(lang: Lang, token: &str) -> bool {
    const SHARED: &[&str] = &[
        "if", "else", "for", "while", "return", "break", "continue", "in", "true", "false", "null",
        "None", "self", "this", "new", "as", "and", "or", "not",
    ];
    if SHARED.contains(&token) {
        return true;
    }
    if definition_keywords(lang).contains(&token) || is_modifier(lang, token) {
        return true;
    }
    match lang {
        Lang::Rust => matches!(
            token,
            "let"
                | "mut"
                | "match"
                | "impl"
                | "where"
                | "use"
                | "crate"
                | "super"
                | "ref"
                | "dyn"
                | "move"
                | "loop"
                | "Self"
                | "await"
        ),
        Lang::Go => matches!(
            token,
            "package"
                | "import"
                | "range"
                | "defer"
                | "go"
                | "chan"
                | "map"
                | "switch"
                | "case"
                | "select"
                | "nil"
        ),
        Lang::TsJs => matches!(
            token,
            "var"
                | "await"
                | "typeof"
                | "instanceof"
                | "switch"
                | "case"
                | "throw"
                | "try"
                | "catch"
                | "finally"
                | "undefined"
                | "of"
                | "extends"
                | "implements"
                | "import"
                | "from"
        ),
        Lang::Python => matches!(
            token,
            "import"
                | "elif"
                | "try"
                | "except"
                | "finally"
                | "with"
                | "lambda"
                | "pass"
                | "raise"
                | "yield"
                | "global"
                | "nonlocal"
                | "is"
                | "True"
                | "False"
        ),
        Lang::Swift => matches!(
            token,
            "import"
                | "guard"
                | "switch"
                | "case"
                | "default"
                | "where"
                | "try"
                | "catch"
                | "throw"
                | "defer"
                | "init"
                | "deinit"
                | "get"
                | "set"
                | "willSet"
                | "didSet"
                | "some"
                | "any"
                | "associatedtype"
        ),
        Lang::Kotlin => matches!(
            token,
            "package"
                | "import"
                | "when"
                | "is"
                | "in"
                | "as"
                | "by"
                | "get"
                | "set"
                | "constructor"
                | "init"
                | "where"
        ),
    }
}

/// Split off the leading whitespace-delimited token.
fn split_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..end], &s[end..]))
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Take the identifier at the very start of `s`, ignoring leading whitespace.
fn leading_identifier(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let mut chars = s.char_indices();
    let (_, first) = chars.next()?;
    if !is_ident_start(first) {
        return None;
    }
    let end = chars
        .find(|(_, c)| !is_ident_continue(*c))
        .map_or(s.len(), |(i, _)| i);
    Some(&s[..end])
}

/// Skip a balanced `(...)` group at the start of `s`. Used for Go receivers.
fn skip_paren_group(s: &str) -> Option<&str> {
    let s = s.trim_start();
    if !s.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[idx + 1..]);
                }
            }
            _ => {}
        }
    }
    None
}

/// If `line` declares a named symbol, return its kind keyword and name.
///
/// The kind is the source keyword itself (`fn`, `func`, `class`, ...) so the
/// popup can show what the reader would have typed.
///
/// Indented local variable bindings (`const`/`let` in TS/JS without `export`/
/// `declare`, indented `var`/`const` in Go, bare indented `let`/`var`/`val` in
/// Swift/Kotlin) are skipped so local variables do not pollute symbol lookup.
pub fn definition_in_line(path: &str, line: &str) -> Option<(&'static str, String)> {
    let lang = lang_for_path(path)?;
    let is_unindented = line == line.trim_start();
    let mut rest = line;
    let mut modifiers: Vec<&str> = Vec::new();

    loop {
        let (token, after) = split_token(rest)?;
        if lang == Lang::Swift
            && token == "class"
            && split_token(after).is_some_and(|(next, _)| next == "func")
        {
            // `class func` declares a method; `class Foo` declares a type.
            modifiers.push(token);
            rest = after;
            continue;
        }
        if let Some(keyword) = definition_keywords(lang)
            .iter()
            .find(|keyword| **keyword == token)
        {
            if is_indented_local_binding(lang, keyword, is_unindented, &modifiers) {
                return None;
            }
            let name = definition_name(lang, keyword, after)?;
            return Some((keyword, name));
        }
        if !is_modifier(lang, token) {
            return ts_method_in_line(lang, rest);
        }
        modifiers.push(token);
        rest = after;
    }
}

fn is_indented_local_binding(
    lang: Lang,
    keyword: &str,
    is_unindented: bool,
    modifiers: &[&str],
) -> bool {
    if is_unindented {
        return false;
    }
    match lang {
        Lang::TsJs => {
            matches!(keyword, "const" | "let")
                && !modifiers.iter().any(|m| matches!(*m, "export" | "declare"))
        }
        Lang::Go => matches!(keyword, "const" | "var"),
        Lang::Swift => matches!(keyword, "let" | "var") && modifiers.is_empty(),
        Lang::Kotlin => matches!(keyword, "val" | "var") && modifiers.is_empty(),
        Lang::Rust | Lang::Python => false,
    }
}

/// TypeScript/JavaScript class methods carry no keyword: `handleClick(e) {`.
///
/// Requiring the paren to touch the name and the line to end in `{` keeps
/// call sites (`foo(x);`) and control flow (`if (x) {`) out.
fn ts_method_in_line(lang: Lang, rest: &str) -> Option<(&'static str, String)> {
    if lang != Lang::TsJs || !rest.trim_end().ends_with('{') {
        return None;
    }
    let trimmed = rest.trim_start();
    let name = leading_identifier(trimmed)?;
    if is_keyword(lang, name) || !trimmed[name.len()..].starts_with('(') {
        return None;
    }
    Some(("method", name.to_string()))
}

fn definition_name(lang: Lang, keyword: &str, after: &str) -> Option<String> {
    // Go methods carry a receiver between the keyword and the name.
    let after = if lang == Lang::Go && keyword == "func" {
        skip_paren_group(after).unwrap_or(after)
    } else {
        after
    };
    leading_identifier(after).map(str::to_string)
}

/// Identifiers on `line`, in order, deduplicated, with keywords, comments,
/// strings, lifetimes, numeric literals, field labels, named arguments, and
/// local bindings removed for supported languages.
///
/// Single-character names are dropped: they are generics and loop variables
/// far more often than something worth jumping to.
pub fn identifiers_in_line(path: &str, line: &str) -> Vec<String> {
    let Some(lang) = lang_for_path(path) else {
        return raw_identifiers_in_line(line);
    };
    let mut state = HunkLexState::default();
    let tokens = lex_code_tokens(lang, line, &mut state);
    let def_name = definition_in_line(path, line).map(|(_, name)| name);
    let mut out: Vec<String> = Vec::new();
    for usage in usages_from_tokens(lang, 0, &tokens, None, def_name.as_deref()) {
        if !out.iter().any(|seen| seen == &usage.name) {
            out.push(usage.name);
        }
    }
    out
}

fn raw_identifiers_in_line(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = line.as_bytes();
    let mut idx = 0;

    while idx < bytes.len() {
        let c = bytes[idx] as char;
        if !is_ident_start(c) {
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < bytes.len() && is_ident_continue(bytes[idx] as char) {
            idx += 1;
        }
        let token = &line[start..idx];
        if token.len() < 2 {
            continue;
        }
        if !out.iter().any(|seen| seen == token) {
            out.push(token.to_string());
        }
    }

    out
}

#[derive(Debug, Clone)]
struct OwnerFrame {
    indent: usize,
    owner: String,
    trait_name: Option<String>,
    is_trait: bool,
    in_mod_tests: bool,
}

#[derive(Default)]
struct OwnerStack {
    frames: Vec<OwnerFrame>,
}

impl OwnerStack {
    fn current(&self) -> Option<&OwnerFrame> {
        self.frames.last()
    }

    fn in_mod_tests(&self) -> bool {
        self.frames.iter().any(|f| f.in_mod_tests)
    }

    fn pop_for_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let indent = leading_indent(line);
        while self.frames.last().is_some_and(|top| indent <= top.indent) {
            self.frames.pop();
        }
    }

    fn maybe_push(&mut self, lang: Lang, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        // Single-line blocks like `impl Foo {}` close immediately.
        let opens_block = match lang {
            Lang::Python => trimmed.ends_with(':'),
            _ => {
                let open = trimmed.bytes().filter(|&b| b == b'{').count();
                let close = trimmed.bytes().filter(|&b| b == b'}').count();
                open > close
            }
        };
        if !opens_block {
            return;
        }
        let indent = leading_indent(line);
        if let Some(frame) = parse_owner_header(lang, trimmed, indent) {
            self.frames.push(frame);
        }
    }
}

fn leading_indent(line: &str) -> usize {
    let mut cols = 0;
    for b in line.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4,
            _ => break,
        }
    }
    cols
}

fn parse_owner_header(lang: Lang, trimmed: &str, indent: usize) -> Option<OwnerFrame> {
    match lang {
        Lang::Rust => {
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("impl")
                && rest
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || c == '<')
            {
                let (owner, trait_name) = parse_rust_impl_target(rest)?;
                return Some(OwnerFrame {
                    indent,
                    owner,
                    trait_name,
                    is_trait: false,
                    in_mod_tests: false,
                });
            }
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("trait")
                && rest.starts_with(char::is_whitespace)
                && let Some(name) = leading_identifier(rest)
            {
                return Some(OwnerFrame {
                    indent,
                    owner: name.to_string(),
                    trait_name: None,
                    is_trait: true,
                    in_mod_tests: false,
                });
            }
            if let Some(rest) = strip_rust_modifiers(trimmed).strip_prefix("mod")
                && rest.starts_with(char::is_whitespace)
                && let Some(name) = leading_identifier(rest)
                && name == "tests"
            {
                return Some(OwnerFrame {
                    indent,
                    owner: String::new(),
                    trait_name: None,
                    is_trait: false,
                    in_mod_tests: true,
                });
            }
            None
        }
        Lang::TsJs => {
            let mut rest = trimmed;
            loop {
                let (tok, after) = split_token(rest)?;
                if tok == "class" {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: false,
                        in_mod_tests: false,
                    });
                }
                if tok == "interface" {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: true,
                        in_mod_tests: false,
                    });
                }
                if !is_modifier(lang, tok) {
                    return None;
                }
                rest = after;
            }
        }
        Lang::Python => {
            let rest = trimmed.strip_prefix("class")?;
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            let name = leading_identifier(rest)?;
            Some(OwnerFrame {
                indent,
                owner: name.to_string(),
                trait_name: None,
                is_trait: false,
                in_mod_tests: false,
            })
        }
        Lang::Swift | Lang::Kotlin => {
            let mut rest = trimmed;
            loop {
                let (tok, after) = split_token(rest)?;
                if matches!(
                    tok,
                    "class" | "struct" | "enum" | "actor" | "extension" | "object"
                ) {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: false,
                        in_mod_tests: false,
                    });
                }
                if matches!(tok, "protocol" | "interface") {
                    let name = leading_identifier(after)?;
                    return Some(OwnerFrame {
                        indent,
                        owner: name.to_string(),
                        trait_name: None,
                        is_trait: true,
                        in_mod_tests: false,
                    });
                }
                if !is_modifier(lang, tok) {
                    return None;
                }
                rest = after;
            }
        }
        Lang::Go => None,
    }
}

fn strip_rust_modifiers(mut s: &str) -> &str {
    loop {
        let Some((tok, after)) = split_token(s) else {
            return s;
        };
        if is_modifier(Lang::Rust, tok) {
            s = after.trim_start();
        } else {
            return s.trim_start();
        }
    }
}

fn skip_angle_group(s: &str) -> &str {
    let s = s.trim_start();
    if !s.starts_with('<') {
        return s;
    }
    let mut depth = 0usize;
    for (idx, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return &s[idx + 1..];
                }
            }
            _ => {}
        }
    }
    s
}

/// Parse `impl<T> Foo<T> {` -> `("Foo", None)` and
/// `impl<T> Trait<T> for crate::Foo<T> {` -> `("Foo", Some("Trait"))`.
fn parse_rust_impl_target(after_impl: &str) -> Option<(String, Option<String>)> {
    let mut s = skip_angle_group(after_impl).trim_start();
    if let Some(before_brace) = s.split('{').next() {
        s = before_brace.trim();
    }
    if let Some(before_where) = s.split(" where ").next() {
        s = before_where.trim();
    }
    if let Some((trait_part, type_part)) = split_top_level_for(s) {
        let owner = extract_base_type_ident(type_part)?;
        let trait_name = extract_base_type_ident(trait_part);
        Some((owner, trait_name))
    } else {
        let owner = extract_base_type_ident(s)?;
        Some((owner, None))
    }
}

fn split_top_level_for(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'<' => angle += 1,
            b'>' => angle = angle.saturating_sub(1),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'f' if angle == 0 && paren == 0 => {
                let prev_ws = i > 0 && bytes[i - 1].is_ascii_whitespace();
                let next_ws = i + 3 < bytes.len() && bytes[i + 3].is_ascii_whitespace();
                if prev_ws && next_ws && s[i..].starts_with("for") {
                    return Some((s[..i].trim(), s[i + 3..].trim()));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn extract_base_type_ident(mut s: &str) -> Option<String> {
    s = s.trim();
    while let Some(rest) = s
        .strip_prefix('&')
        .or_else(|| s.strip_prefix("mut "))
        .or_else(|| s.strip_prefix("dyn "))
        .or_else(|| s.strip_prefix('*'))
    {
        s = rest.trim_start();
    }
    // Strip Rust lifetime after `&`, e.g. `&'a Foo`
    if s.starts_with('\'')
        && let Some((_, after)) = split_token(s)
    {
        s = after.trim_start();
        if let Some(after_mut) = s.strip_prefix("mut ") {
            s = after_mut.trim_start();
        }
    }
    // Stop at generic `<` or `[`
    let before_generics = s.split(['<', '[', '(']).next().unwrap_or(s).trim();
    // Take final `::` or `.` segment
    let last_seg = before_generics
        .rsplit("::")
        .next()
        .unwrap_or(before_generics)
        .rsplit('.')
        .next()
        .unwrap_or(before_generics)
        .trim();
    leading_identifier(last_seg).map(str::to_string)
}

fn fallback_definition_info(
    path: &str,
    line_no: u64,
    line: &str,
    kind: &'static str,
    name: &str,
    enclosing: Option<&OwnerFrame>,
    follow_up_lines: &[&str],
) -> SourceSymbolDef {
    let lang = lang_for_path(path);
    let trimmed = line.trim();
    let is_unindented = line == line.trim_start();
    let owner = enclosing
        .filter(|e| !e.owner.is_empty())
        .map(|e| e.owner.clone());
    let trait_name = enclosing.and_then(|e| e.trait_name.clone());
    let owner_is_trait = enclosing.is_some_and(|e| e.is_trait);
    let in_mod_tests = enclosing.is_some_and(|e| e.in_mod_tests);

    let mut def = SourceSymbolDef {
        line: line_no,
        kind,
        name: name.to_string(),
        scope: SymbolDefScope::TopLevel,
        owner,
        trait_name,
        owner_is_trait,
        is_file_private: in_mod_tests,
    };

    match lang {
        Some(Lang::Rust) => {
            if kind == "fn" {
                let takes_self = rust_fn_takes_self(line, follow_up_lines);
                if takes_self {
                    def.scope = SymbolDefScope::Method;
                } else if def.owner.is_some()
                    || (!is_unindented
                        && (trimmed.starts_with("pub")
                            || trimmed.contains("-> Self")
                            || trimmed.contains("Option<Self>")
                            || trimmed.contains("Result<Self")))
                {
                    def.scope = SymbolDefScope::Associated;
                }
            } else if matches!(kind, "const" | "type") && def.owner.is_some() {
                def.scope = SymbolDefScope::Associated;
            }
        }
        Some(Lang::Go) => {
            if kind == "func"
                && let Some(after_func) = trimmed.strip_prefix("func").map(str::trim_start)
                && after_func.starts_with('(')
            {
                def.scope = SymbolDefScope::Method;
                def.owner = parse_go_receiver_type(after_func);
            }
        }
        Some(Lang::TsJs) => {
            if kind == "method" {
                if has_modifier_token(trimmed, "static") {
                    def.scope = SymbolDefScope::Associated;
                } else {
                    def.scope = SymbolDefScope::Method;
                }
                if has_modifier_token(trimmed, "private") {
                    def.is_file_private = true;
                }
            }
        }
        Some(Lang::Python) => {
            if kind == "def" && python_def_takes_self(line, follow_up_lines) {
                def.scope = SymbolDefScope::Method;
            }
        }
        Some(Lang::Swift) => {
            if has_modifier_token(trimmed, "private") || has_modifier_token(trimmed, "fileprivate")
            {
                def.is_file_private = true;
            }
            if kind == "func" {
                if has_modifier_token(trimmed, "static") || trimmed.contains("class func ") {
                    def.scope = SymbolDefScope::Associated;
                } else if !is_unindented || def.owner.is_some() {
                    def.scope = SymbolDefScope::Method;
                }
            }
        }
        Some(Lang::Kotlin) => {
            if has_modifier_token(trimmed, "private") {
                def.is_file_private = true;
            }
            if kind == "fun" && (!is_unindented || def.owner.is_some()) {
                def.scope = SymbolDefScope::Method;
            }
        }
        None => {}
    }

    def
}

fn has_modifier_token(trimmed: &str, target: &str) -> bool {
    trimmed.split_whitespace().take(5).any(|tok| tok == target)
}

fn rust_fn_takes_self(line: &str, follow_up_lines: &[&str]) -> bool {
    let Some(open) = line.find('(') else {
        return false;
    };
    let rest = line[open + 1..].trim_start();
    if !rest.is_empty() && !rest.starts_with("//") {
        return starts_with_rust_self_param(rest);
    }
    for next in follow_up_lines {
        let t = next.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if t.starts_with(')') {
            return false;
        }
        return starts_with_rust_self_param(t);
    }
    false
}

fn starts_with_rust_self_param(s: &str) -> bool {
    let mut s = s.trim_start();
    if let Some(rest) = s.strip_prefix('&') {
        s = rest.trim_start();
        if s.starts_with('\'')
            && let Some((_, after)) = split_token(s)
        {
            s = after.trim_start();
        }
    }
    if let Some(rest) = s.strip_prefix("mut")
        && rest.starts_with(char::is_whitespace)
    {
        s = rest.trim_start();
    }
    if let Some(rest) = s.strip_prefix("self") {
        return rest.chars().next().is_none_or(|c| !is_ident_continue(c));
    }
    false
}

fn python_def_takes_self(line: &str, follow_up_lines: &[&str]) -> bool {
    let Some(open) = line.find('(') else {
        return false;
    };
    let rest = line[open + 1..].trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return leading_identifier(rest).is_some_and(|id| id == "self" || id == "cls");
    }
    for next in follow_up_lines {
        let t = next.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with(')') {
            return false;
        }
        return leading_identifier(t).is_some_and(|id| id == "self" || id == "cls");
    }
    false
}

fn parse_go_receiver_type(after_func: &str) -> Option<String> {
    let rest = after_func.strip_prefix('(')?;
    let close = rest.find(')')?;
    let inside = rest[..close].trim();
    // Receiver is either `s *Server`, `s Server`, or `*Server`
    let type_part = inside.split_whitespace().last()?;
    extract_base_type_ident(type_part)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Ident,
    Punct,
}

#[derive(Debug, Clone, Copy)]
struct CodeToken<'a> {
    kind: TokenKind,
    text: &'a str,
    paren_depth: usize,
    bracket_depth: usize,
    brace_depth: usize,
}

#[derive(Default)]
struct HunkLexState {
    block_comment_depth: usize,
    py_triple_quote: Option<u8>,
}

impl HunkLexState {
    fn for_hunk(lang: Lang, lines: &[&str]) -> Self {
        let block_comment_depth = if hunk_starts_in_block_comment(lang, lines) {
            1
        } else {
            0
        };
        Self {
            block_comment_depth,
            py_triple_quote: None,
        }
    }
}

fn hunk_starts_in_block_comment(lang: Lang, lines: &[&str]) -> bool {
    if lang == Lang::Python {
        return false;
    }
    for line in lines {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_double = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_double {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_double = false;
                }
                i += 1;
                continue;
            }
            if b == b'"' {
                in_double = true;
                i += 1;
                continue;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                break;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
                return false;
            }
            if b == b'*' && bytes.get(i + 1) == Some(&b'/') {
                return true;
            }
            i += 1;
        }
    }
    false
}

fn is_rust_ignored_attribute_line(trimmed: &str) -> bool {
    let Some(rest) = trimmed
        .strip_prefix("#![")
        .or_else(|| trimmed.strip_prefix("#["))
    else {
        return false;
    };
    let Some(attr_name) = leading_identifier(rest) else {
        return false;
    };
    matches!(
        attr_name,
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
    )
}

fn lex_code_tokens<'a>(lang: Lang, line: &'a str, state: &mut HunkLexState) -> Vec<CodeToken<'a>> {
    if lang == Lang::Rust
        && state.block_comment_depth == 0
        && is_rust_ignored_attribute_line(line.trim())
    {
        return Vec::new();
    }
    let mut tokens = Vec::new();
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    lex_code_slice(
        lang,
        line,
        state,
        &mut tokens,
        &mut paren_depth,
        &mut bracket_depth,
        &mut brace_depth,
    );
    tokens
}

fn lex_code_slice<'a>(
    lang: Lang,
    line: &'a str,
    state: &mut HunkLexState,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let nested_block_comments = matches!(lang, Lang::Rust | Lang::Swift | Lang::Kotlin);

    while i < bytes.len() {
        // Inside multi-line block comment
        if state.block_comment_depth > 0 {
            if nested_block_comments && bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                state.block_comment_depth += 1;
                i += 2;
            } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                state.block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        // Inside Python multi-line triple-quoted string
        if let Some(quote) = state.py_triple_quote {
            if bytes[i] == b'\\' {
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == quote
                && bytes.get(i + 1) == Some(&quote)
                && bytes.get(i + 2) == Some(&quote)
            {
                state.py_triple_quote = None;
                i += 3;
                continue;
            }
            i += 1;
            continue;
        }

        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comments
        if lang == Lang::Python && b == b'#' {
            break;
        }
        if lang != Lang::Python && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            break;
        }

        // Block comment start
        if lang != Lang::Python && b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            state.block_comment_depth = 1;
            i += 2;
            continue;
        }

        // Rust raw/byte/c string literals: r"...", r#"..."#, b"...", br#"..."#, c"...", cr#"..."#
        if lang == Lang::Rust
            && let Some(next_idx) = try_skip_rust_prefixed_string(bytes, i)
        {
            i = next_idx;
            continue;
        }

        // Python prefixed string literals: f"...", r"...", b"...", u"...", fr"""...""", etc.
        if lang == Lang::Python
            && let Some(next_idx) = try_lex_python_prefixed_string(
                line,
                i,
                state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            )
        {
            i = next_idx;
            continue;
        }

        // Double-quoted strings (including Swift/Kotlin interpolation and Python triple quotes)
        if b == b'"' {
            if lang == Lang::Python
                && bytes.get(i + 1) == Some(&b'"')
                && bytes.get(i + 2) == Some(&b'"')
            {
                state.py_triple_quote = Some(b'"');
                i += 3;
                continue;
            }
            i = lex_double_quoted_string(
                lang,
                line,
                i,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            continue;
        }

        // Single-quoted strings, char literals, and Rust lifetimes/labels
        if b == b'\'' {
            if lang == Lang::Python
                && bytes.get(i + 1) == Some(&b'\'')
                && bytes.get(i + 2) == Some(&b'\'')
            {
                state.py_triple_quote = Some(b'\'');
                i += 3;
                continue;
            }
            i = skip_single_quote(lang, bytes, i);
            continue;
        }

        // Backtick strings: Go raw strings, TS/JS template literals
        if b == b'`' {
            if lang == Lang::Go {
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                continue;
            }
            if lang == Lang::TsJs {
                i = lex_ts_template_string(
                    line,
                    i,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
                continue;
            }
        }

        // Numeric literals (skip `0xff`, `0b101`, `10usize`, `3.14e-2f64`, etc.)
        if b.is_ascii_digit() {
            i = skip_numeric_literal(bytes, i);
            continue;
        }

        // Identifier
        if is_ident_start(b as char) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_continue(bytes[i] as char) {
                i += 1;
            }
            tokens.push(CodeToken {
                kind: TokenKind::Ident,
                text: &line[start..i],
                paren_depth: *paren_depth,
                bracket_depth: *bracket_depth,
                brace_depth: *brace_depth,
            });
            continue;
        }

        // Multi-char punctuation
        if let Some(len) = multi_char_punct_len(bytes, i) {
            tokens.push(CodeToken {
                kind: TokenKind::Punct,
                text: &line[i..i + len],
                paren_depth: *paren_depth,
                bracket_depth: *bracket_depth,
                brace_depth: *brace_depth,
            });
            i += len;
            continue;
        }

        // Single-char punctuation (advance by full UTF-8 char if non-ASCII)
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        match b {
            b'(' => *paren_depth += 1,
            b')' => *paren_depth = paren_depth.saturating_sub(1),
            b'[' => *bracket_depth += 1,
            b']' => *bracket_depth = bracket_depth.saturating_sub(1),
            b'{' => *brace_depth += 1,
            b'}' => *brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        tokens.push(CodeToken {
            kind: TokenKind::Punct,
            text: &line[i..i + ch_len],
            paren_depth: *paren_depth,
            bracket_depth: *bracket_depth,
            brace_depth: *brace_depth,
        });
        i += ch_len;
    }
}

fn multi_char_punct_len(bytes: &[u8], i: usize) -> Option<usize> {
    let b0 = bytes[i];
    let b1 = *bytes.get(i + 1)?;
    if b0 == b'.' && b1 == b'.' {
        return Some(if bytes.get(i + 2) == Some(&b'.') {
            3
        } else {
            2
        });
    }
    match (b0, b1) {
        (b':', b':')
        | (b'?', b'.')
        | (b'-', b'>')
        | (b'=', b'>')
        | (b':', b'=')
        | (b'=', b'=')
        | (b'!', b'=')
        | (b'<', b'=')
        | (b'>', b'=') => Some(2),
        _ => None,
    }
}

fn skip_numeric_literal(bytes: &[u8], mut i: usize) -> usize {
    if bytes[i] == b'0'
        && matches!(
            bytes.get(i + 1),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    // Optional fractional digits (not `.method()` or `..`)
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    // Optional exponent `e+10` / `E-2`
    if matches!(bytes.get(i), Some(b'e' | b'E'))
        && (bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
            || (matches!(bytes.get(i + 1), Some(b'+' | b'-'))
                && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)))
    {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    // Optional type suffix (`usize`, `u8`, `f64`, `i32`, `L`, `n`, ...)
    while i < bytes.len() && is_ident_continue(bytes[i] as char) {
        i += 1;
    }
    i
}

fn try_skip_rust_prefixed_string(bytes: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    let is_raw = match (bytes.get(j), bytes.get(j + 1)) {
        (Some(b'r'), Some(b'"' | b'#')) => {
            j += 1;
            true
        }
        (Some(b'b' | b'c'), Some(b'r')) if matches!(bytes.get(j + 2), Some(b'"' | b'#')) => {
            j += 2;
            true
        }
        (Some(b'b' | b'c'), Some(b'"')) => {
            j += 1;
            false
        }
        (Some(b'b'), Some(b'\'')) => {
            return Some(skip_single_quote(Lang::Rust, bytes, j + 1));
        }
        _ => return None,
    };

    if !is_raw {
        // Skip normal `"..."`
        j += 1;
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == b'"' {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }

    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut matched = 0;
            while matched < hashes && bytes.get(j + 1 + matched) == Some(&b'#') {
                matched += 1;
            }
            if matched == hashes {
                return Some(j + 1 + hashes);
            }
        }
        j += 1;
    }
    Some(bytes.len())
}

fn try_lex_python_prefixed_string<'a>(
    line: &'a str,
    i: usize,
    state: &mut HunkLexState,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut j = i;
    let mut is_fstring = false;
    while j < bytes.len() && j - i < 2 {
        match bytes[j] {
            b'f' | b'F' => {
                is_fstring = true;
                j += 1;
            }
            b'r' | b'R' | b'b' | b'B' | b'u' | b'U' => {
                j += 1;
            }
            _ => break,
        }
    }
    if j == i {
        return None;
    }
    let quote = *bytes.get(j)?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let is_triple = bytes.get(j + 1) == Some(&quote) && bytes.get(j + 2) == Some(&quote);
    if is_triple {
        state.py_triple_quote = Some(quote);
        return Some(j + 3);
    }
    j += 1;
    if !is_fstring {
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == quote {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }

    // Python f-string: skip literal text, lex `{expr}` interpolations.
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == quote {
            return Some(j + 1);
        }
        if bytes[j] == b'{' {
            if bytes.get(j + 1) == Some(&b'{') {
                j += 2;
                continue;
            }
            let expr_start = j + 1;
            j += 1;
            let mut depth = 1usize;
            let mut expr_end = None;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            if expr_end.is_none() {
                                expr_end = Some(j);
                            }
                            j += 1;
                            break;
                        }
                    }
                    b':' | b'!' if depth == 1 && expr_end.is_none() => {
                        expr_end = Some(j);
                    }
                    _ => {}
                }
                j += 1;
            }
            let end = expr_end.unwrap_or(j);
            if end > expr_start {
                let mut inner_state = HunkLexState::default();
                lex_code_slice(
                    Lang::Python,
                    &line[expr_start..end],
                    &mut inner_state,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
            }
            continue;
        }
        j += 1;
    }
    Some(bytes.len())
}

fn lex_double_quoted_string<'a>(
    lang: Lang,
    line: &'a str,
    start: usize,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> usize {
    let bytes = line.as_bytes();
    let mut j = start + 1;
    while j < bytes.len() {
        if lang == Lang::Swift && bytes[j] == b'\\' && bytes.get(j + 1) == Some(&b'(') {
            let expr_start = j + 2;
            j += 2;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let mut inner_state = HunkLexState::default();
            lex_code_slice(
                lang,
                &line[expr_start..j],
                &mut inner_state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            j = (j + 1).min(bytes.len());
            continue;
        }
        if lang == Lang::Kotlin && bytes[j] == b'$' {
            if bytes.get(j + 1) == Some(&b'{') {
                let expr_start = j + 2;
                j += 2;
                let mut depth = 1usize;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let mut inner_state = HunkLexState::default();
                lex_code_slice(
                    lang,
                    &line[expr_start..j],
                    &mut inner_state,
                    tokens,
                    paren_depth,
                    bracket_depth,
                    brace_depth,
                );
                j = (j + 1).min(bytes.len());
                continue;
            } else if bytes.get(j + 1).is_some_and(|&c| is_ident_start(c as char)) {
                let id_start = j + 1;
                j += 2;
                while j < bytes.len() && is_ident_continue(bytes[j] as char) {
                    j += 1;
                }
                tokens.push(CodeToken {
                    kind: TokenKind::Ident,
                    text: &line[id_start..j],
                    paren_depth: *paren_depth,
                    bracket_depth: *bracket_depth,
                    brace_depth: *brace_depth,
                });
                continue;
            }
        }
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'"' {
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

fn lex_ts_template_string<'a>(
    line: &'a str,
    start: usize,
    tokens: &mut Vec<CodeToken<'a>>,
    paren_depth: &mut usize,
    bracket_depth: &mut usize,
    brace_depth: &mut usize,
) -> usize {
    let bytes = line.as_bytes();
    let mut j = start + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'`' {
            return j + 1;
        }
        if bytes[j] == b'$' && bytes.get(j + 1) == Some(&b'{') {
            let expr_start = j + 2;
            j += 2;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let mut inner_state = HunkLexState::default();
            lex_code_slice(
                Lang::TsJs,
                &line[expr_start..j],
                &mut inner_state,
                tokens,
                paren_depth,
                bracket_depth,
                brace_depth,
            );
            j = (j + 1).min(bytes.len());
            continue;
        }
        j += 1;
    }
    bytes.len()
}

fn skip_single_quote(lang: Lang, bytes: &[u8], start: usize) -> usize {
    match lang {
        Lang::Rust => {
            // Char literal: `'\n'`, `'\u{1234}'`, `'a'`
            if bytes.get(start + 1) == Some(&b'\\') {
                let mut j = start + 2;
                while j < bytes.len() && bytes[j] != b'\'' {
                    j += 1;
                }
                return (j + 1).min(bytes.len());
            }
            if bytes.get(start + 2) == Some(&b'\'') {
                return start + 3;
            }
            // Lifetime or loop label: `'a`, `'static`, `'ctx`
            let mut j = start + 1;
            while j < bytes.len() && is_ident_continue(bytes[j] as char) {
                j += 1;
            }
            j
        }
        Lang::TsJs | Lang::Python | Lang::Go | Lang::Kotlin => {
            let mut j = start + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j = (j + 2).min(bytes.len());
                    continue;
                }
                if bytes[j] == b'\'' {
                    return j + 1;
                }
                j += 1;
            }
            bytes.len()
        }
        Lang::Swift => start + 1,
    }
}

fn usages_from_tokens(
    lang: Lang,
    line_no: u64,
    tokens: &[CodeToken<'_>],
    enclosing_owner: Option<&str>,
    line_def_name: Option<&str>,
) -> Vec<SourceSymbolUsage> {
    let mut out = Vec::new();
    let is_import_line = tokens
        .first()
        .is_some_and(|t| t.kind == TokenKind::Ident && matches!(t.text, "use" | "import" | "from"))
        || (tokens.first().is_some_and(|t| t.text == "pub")
            && tokens.get(1).is_some_and(|t| t.text == "use"));

    for (i, tok) in tokens.iter().enumerate() {
        if tok.kind != TokenKind::Ident {
            continue;
        }
        if tok.text.len() < 2 || is_keyword(lang, tok.text) {
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| tokens.get(j));
        let next = tokens.get(i + 1);
        let is_declared_here = line_def_name == Some(tok.text);

        if !is_declared_here && is_non_reference_position(lang, tokens, i, is_import_line) {
            continue;
        }

        let is_call = token_is_call(lang, tokens, i);
        let (role, qualifier) = match prev {
            Some(p) if p.kind == TokenKind::Punct && p.text == "::" => (
                SymbolUsageRole::PathQualified { is_call },
                qualifier_before_path_sep(tokens, i - 1),
            ),
            Some(p) if p.kind == TokenKind::Punct && matches!(p.text, "." | "?.") => {
                let qualifier = i
                    .checked_sub(2)
                    .and_then(|j| tokens.get(j))
                    .filter(|t| t.kind == TokenKind::Ident)
                    .map(|t| t.text.to_string());
                (SymbolUsageRole::Member { is_call }, qualifier)
            }
            _ => (SymbolUsageRole::Bare { is_call }, None),
        };

        let _ = next;
        out.push(SourceSymbolUsage {
            line: line_no,
            name: tok.text.to_string(),
            role,
            qualifier,
            enclosing_owner: enclosing_owner.map(str::to_string),
            is_locally_bound: false,
            is_type_position: false,
        });
    }

    out
}

fn is_non_reference_position(
    lang: Lang,
    tokens: &[CodeToken<'_>],
    i: usize,
    is_import_line: bool,
) -> bool {
    let tok = &tokens[i];
    let prev = i.checked_sub(1).and_then(|j| tokens.get(j));
    let prev2 = i.checked_sub(2).and_then(|j| tokens.get(j));
    let next = tokens.get(i + 1);
    let next2 = tokens.get(i + 2);

    // Import alias: `use foo::bar as alias`, `import { a as b }`
    if is_import_line && prev.is_some_and(|p| p.kind == TokenKind::Ident && p.text == "as") {
        return true;
    }

    match lang {
        Lang::Rust => {
            // Struct field label / param name / `let name: T` (single `:`, not `::`)
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.kind == TokenKind::Ident && p.text == "where")
            {
                return true;
            }
            // Local variable binding: `let [mut|ref] name [= | : | ;]`
            let preceded_by_let = prev.is_some_and(|p| p.text == "let")
                || (prev.is_some_and(|p| matches!(p.text, "mut" | "ref"))
                    && prev2.is_some_and(|p| matches!(p.text, "let" | "ref")));
            if preceded_by_let
                && next.is_some_and(|n| {
                    n.kind == TokenKind::Punct && matches!(n.text, "=" | ":" | ";")
                })
            {
                return true;
            }
            // Loop variable binding: `for name in ...`
            if prev.is_some_and(|p| p.text == "for")
                && next.is_some_and(|n| n.kind == TokenKind::Ident && n.text == "in")
            {
                return true;
            }
            false
        }
        Lang::TsJs => {
            // Object literal key / interface property / param type: `name:` or `name?:`
            let followed_by_colon = next
                .is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                || (next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "?")
                    && next2.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":"));
            if followed_by_colon && !prev.is_some_and(|p| p.text == "?" || p.text == "case") {
                return true;
            }
            // Local variable declaration: `const/let/var name = ...`
            if prev.is_some_and(|p| matches!(p.text, "const" | "let" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":" | ";" | "of" | "in"))
            {
                return true;
            }
            false
        }
        Lang::Python => {
            // Keyword argument: `foo(target=1)`
            if tok.paren_depth > 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=")
            {
                return true;
            }
            // Parameter / variable annotation (not slice `a[x:y]` or dict `{k: v}`)
            if tok.bracket_depth == 0
                && tok.brace_depth == 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            // Top-of-statement assignment: `target = expr`
            if i == 0 && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=") {
                return true;
            }
            false
        }
        Lang::Go => {
            // Struct literal field key `Foo{Target: x}` or label (not `case Target:`)
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            // Short variable declaration `target := expr`
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":=") {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "var" | "const")) {
                return true;
            }
            false
        }
        Lang::Swift => {
            // Argument label / param / var annotation: `foo(target: 1)`
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "?" || p.text == "case")
            {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "let" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":"))
            {
                return true;
            }
            false
        }
        Lang::Kotlin => {
            // Named argument: `foo(target = 1)`
            if tok.paren_depth > 0
                && next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == "=")
            {
                return true;
            }
            // Param / property type annotation
            if next.is_some_and(|n| n.kind == TokenKind::Punct && n.text == ":")
                && !prev.is_some_and(|p| p.text == "case")
            {
                return true;
            }
            if prev.is_some_and(|p| matches!(p.text, "val" | "var"))
                && next.is_some_and(|n| matches!(n.text, "=" | ":"))
            {
                return true;
            }
            false
        }
    }
}

fn token_is_call(lang: Lang, tokens: &[CodeToken<'_>], i: usize) -> bool {
    let Some(next) = tokens.get(i + 1) else {
        return false;
    };
    if next.kind == TokenKind::Punct && next.text == "(" {
        return true;
    }
    if lang == Lang::Rust && next.kind == TokenKind::Punct && next.text == "!" {
        return true;
    }
    // Rust turbofish call: `foo::<T>(...)`
    if lang == Lang::Rust
        && next.kind == TokenKind::Punct
        && next.text == "::"
        && tokens
            .get(i + 2)
            .is_some_and(|t| t.kind == TokenKind::Punct && t.text == "<")
    {
        return angle_group_followed_by_paren(tokens, i + 2);
    }
    // TS/Swift/Kotlin generic call: `foo<T>(...)`
    if matches!(lang, Lang::TsJs | Lang::Swift | Lang::Kotlin)
        && next.kind == TokenKind::Punct
        && next.text == "<"
    {
        return angle_group_followed_by_paren(tokens, i + 1);
    }
    false
}

fn angle_group_followed_by_paren(tokens: &[CodeToken<'_>], start: usize) -> bool {
    let mut depth = 0usize;
    let mut j = start;
    while j < tokens.len() {
        let t = tokens[j];
        if t.kind == TokenKind::Punct {
            if t.text == "<" {
                depth += 1;
            } else if t.text == ">" {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return tokens
                        .get(j + 1)
                        .is_some_and(|n| n.kind == TokenKind::Punct && n.text == "(");
                }
            }
        }
        j += 1;
    }
    false
}

fn qualifier_before_path_sep(tokens: &[CodeToken<'_>], sep_idx: usize) -> Option<String> {
    let mut j = sep_idx.checked_sub(1)?;
    // Skip turbofish `Vec::<T>::from`
    if tokens[j].kind == TokenKind::Punct && tokens[j].text == ">" {
        let mut depth = 1usize;
        while j > 0 && depth > 0 {
            j -= 1;
            if tokens[j].kind == TokenKind::Punct {
                if tokens[j].text == ">" {
                    depth += 1;
                } else if tokens[j].text == "<" {
                    depth -= 1;
                }
            }
        }
        // Step over `::` before `<` if present
        j = j.checked_sub(1)?;
        if tokens[j].kind == TokenKind::Punct && tokens[j].text == "::" {
            j = j.checked_sub(1)?;
        }
    }
    (tokens[j].kind == TokenKind::Ident).then(|| tokens[j].text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
