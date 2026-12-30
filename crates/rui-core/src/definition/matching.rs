use std::path::Path;

use crate::source::{
    SourceAnalyzer, SourceSymbolDef, SourceSymbolUsage, SymbolDefScope, SymbolUsageRole,
};
use crate::types::DiffFile;

use super::lang::{Lang, is_keyword, lang_for_path};
use super::lexer::{HunkLexState, lex_code_tokens, usages_from_tokens};
use super::parser::{OwnerStack, definition_in_line, fallback_definition_info};
use super::{DefinitionSite, SourceAnalysisCache, collect_hunk_new_lines};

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

pub(super) fn same_directory(a: &str, b: &str) -> bool {
    let dir_a = a.rsplit_once('/').map_or("", |(d, _)| d);
    let dir_b = b.rsplit_once('/').map_or("", |(d, _)| d);
    dir_a == dir_b
}
