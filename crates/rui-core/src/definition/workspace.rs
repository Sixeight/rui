use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use crate::source::{SourceAnalyzer, SourceSymbolUsage, SymbolUsageRole};

use super::SourceAnalysisCache;
use super::lang::lang_for_path;
use super::matching::is_usage_compatible_with_def;
use super::parser::{definition_in_line, fallback_definition_info};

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
