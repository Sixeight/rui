use std::collections::{BTreeMap, HashMap, HashSet};

use crate::pipeline::tokenize::tokenize_for_diff;
use crate::pipeline::types::{AnnotatedDiff, AnnotatedLineKind};
use crate::types::{DiffFile, DiffHunk, DiffLine, DiffWalkItem, DiffWalkKind, walk_diff};

#[derive(Debug, Clone)]
pub struct SubstitutionDetection {
    pub block_index: usize,
    pub pairs: Vec<(String, String)>, // (old_token, new_token)
}

/// Longest single line the token-level passes will look at. Beyond this the
/// line is almost certainly generated (minified bundle, embedded data) and the
/// quadratic passes stop paying for themselves.
pub(crate) const MAX_LINE_BYTES_FOR_TOKEN_DIFF: usize = 4_096;

/// Upper bound on the LCS DP table.
const MAX_LCS_CELLS: usize = 1_000_000;

/// Detect identifier substitutions in paired blocks.
/// A substitution is detected when the same (old → new) identifier pair appears
/// 2+ times within a paired block (e.g. a variable rename).
pub fn detect_substitutions(annotated: &AnnotatedDiff) -> Vec<SubstitutionDetection> {
    if annotated.paired_blocks.is_empty() {
        return Vec::new();
    }
    // Skip for very large diffs (LCS is O(m*n))
    if annotated.lines.len() > 2000 {
        return Vec::new();
    }
    // A line count says nothing about a minified file, where one line is the
    // whole bundle.
    if annotated
        .lines
        .iter()
        .any(|line| line.content.len() > MAX_LINE_BYTES_FOR_TOKEN_DIFF)
    {
        return Vec::new();
    }
    let mut identifier_presence = None;

    let mut results = Vec::new();

    for (block_idx, block) in annotated.paired_blocks.iter().enumerate() {
        let rem_start = block.start;
        let add_start = block.start + block.removed_count;
        let pair_count = block.removed_count.min(block.added_count);

        if pair_count == 0 {
            continue;
        }

        // Count (old_token → new_token) occurrences across all paired lines
        let mut subs: HashMap<(&str, &str), usize> = HashMap::new();

        for i in 0..pair_count {
            let rem_line = &annotated.lines[rem_start + i];
            let add_line = &annotated.lines[add_start + i];

            if rem_line.kind != AnnotatedLineKind::Removed
                || add_line.kind != AnnotatedLineKind::Added
            {
                continue;
            }

            let old_tokens = tokenize_for_diff(&rem_line.content);
            let new_tokens = tokenize_for_diff(&add_line.content);

            // Use LCS-like approach: find matching tokens, then the differing ones are substitutions
            let diffs = token_diff(&old_tokens, &new_tokens);
            for (old_tok, new_tok) in diffs {
                // Only count identifier tokens (not whitespace or punctuation)
                if is_identifier(old_tok) && is_identifier(new_tok) && old_tok != new_tok {
                    *subs.entry((old_tok, new_tok)).or_insert(0) += 1;
                }
            }
        }

        // Keep pairs that appear 2+ times and represent genuine renames:
        // old must not exist in Context/Added (would mean it survives in new version),
        // new must not exist in Context/Removed (would mean it already existed in old version).
        let mut pairs: Vec<(&str, &str)> = subs
            .into_iter()
            .filter(|(_, count)| *count >= 2)
            .map(|(pair, _)| pair)
            .collect();
        if !pairs.is_empty() {
            let (non_removed_tokens, non_added_tokens) =
                identifier_presence.get_or_insert_with(|| collect_identifier_presence(annotated));
            pairs.retain(|(old, new)| {
                !non_removed_tokens.contains(*old) && !non_added_tokens.contains(*new)
            });
        }
        pairs.sort();

        if !pairs.is_empty() {
            results.push(SubstitutionDetection {
                block_index: block_idx,
                pairs: pairs
                    .into_iter()
                    .map(|(old, new)| (old.to_string(), new.to_string()))
                    .collect(),
            });
        }
    }

    results
}

fn collect_identifier_presence(annotated: &AnnotatedDiff) -> (HashSet<&str>, HashSet<&str>) {
    // Collect tokens from non-removed lines (Context + Added) and non-added lines (Context + Removed).
    // A genuine rename has old only in Removed lines and new only in Added lines.
    let mut non_removed_tokens: HashSet<&str> = HashSet::new();
    let mut non_added_tokens: HashSet<&str> = HashSet::new();
    for line in &annotated.lines {
        match line.kind {
            AnnotatedLineKind::Context => {
                for tok in tokenize_for_diff(&line.content) {
                    if is_identifier(tok) {
                        non_removed_tokens.insert(tok);
                        non_added_tokens.insert(tok);
                    }
                }
            }
            AnnotatedLineKind::Added => {
                for tok in tokenize_for_diff(&line.content) {
                    if is_identifier(tok) {
                        non_removed_tokens.insert(tok);
                    }
                }
            }
            AnnotatedLineKind::Removed => {
                for tok in tokenize_for_diff(&line.content) {
                    if is_identifier(tok) {
                        non_added_tokens.insert(tok);
                    }
                }
            }
            _ => {}
        }
    }

    (non_removed_tokens, non_added_tokens)
}

fn is_identifier(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Identifier renames that hold across a whole PR.
///
/// A pair comes only from a definition renamed in place (`fn old` removed,
/// `fn new` added in the same change), and only when the old name is gone
/// from every surviving line and the new name appears in no old line. Literal
/// swaps such as `true → false` never qualify because they define nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrSubstitutions {
    renames: BTreeMap<String, String>,
}

impl PrSubstitutions {
    pub fn is_empty(&self) -> bool {
        self.renames.is_empty()
    }

    pub fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.renames
            .iter()
            .map(|(old, new)| (old.as_str(), new.as_str()))
    }

    /// `diff_idx` of changed lines whose whole change is applying these
    /// renames. The renamed definitions themselves are left out so the reader
    /// still sees where the rename happened.
    pub fn substitution_lines(&self, file_path: &str, hunks: &[DiffHunk]) -> HashSet<usize> {
        let mut lines = HashSet::new();
        if self.is_empty() {
            return lines;
        }
        let new_names: HashSet<&str> = self.renames.values().map(String::as_str).collect();
        let items: Vec<DiffWalkItem<'_>> = walk_diff(hunks).collect();
        for region in change_regions(&items) {
            let mut added: HashMap<&str, Vec<usize>> = HashMap::new();
            for item in region {
                if let DiffWalkKind::Line(DiffLine::Added(content)) = item.kind
                    && content.len() <= MAX_LINE_BYTES_FOR_TOKEN_DIFF
                    && !defines_any(file_path, content, &new_names)
                {
                    added
                        .entry(content.as_str())
                        .or_default()
                        .push(item.diff_idx);
                }
            }
            if added.is_empty() {
                continue;
            }
            for item in region {
                let DiffWalkKind::Line(DiffLine::Removed(content)) = item.kind else {
                    continue;
                };
                if content.len() > MAX_LINE_BYTES_FOR_TOKEN_DIFF
                    || crate::definition::definition_in_line(file_path, content)
                        .is_some_and(|(_, name)| self.renames.contains_key(&name))
                {
                    continue;
                }
                let Some(renamed) = self.apply(content) else {
                    continue;
                };
                if let Some(added_idx) = added.get_mut(renamed.as_str()).and_then(Vec::pop) {
                    lines.insert(item.diff_idx);
                    lines.insert(added_idx);
                }
            }
        }
        lines
    }

    fn apply(&self, content: &str) -> Option<String> {
        let mut changed = false;
        let mut result = String::with_capacity(content.len());
        for token in tokenize_for_diff(content) {
            match self.renames.get(token) {
                Some(new) => {
                    changed = true;
                    result.push_str(new);
                }
                None => result.push_str(token),
            }
        }
        changed.then_some(result)
    }
}

/// Detection runs on the UI thread once per diff; beyond this many changed
/// lines it would stall a frame (about 30 ms at this size in release builds).
const MAX_PR_CHANGED_LINES_FOR_SUBSTITUTIONS: usize = 50_000;

pub fn detect_pr_substitutions(files: &[DiffFile], ignore_whitespace: bool) -> PrSubstitutions {
    let changed_lines: usize = files.iter().map(DiffFile::change_count).sum();
    if changed_lines > MAX_PR_CHANGED_LINES_FOR_SUBSTITUTIONS {
        return PrSubstitutions::default();
    }
    let mut old_to_new: HashMap<String, HashSet<String>> = HashMap::new();
    let mut new_to_old: HashMap<String, HashSet<String>> = HashMap::new();
    let prepared: Vec<_> = files
        .iter()
        .filter(|file| !file.generated && !file.truncated)
        .map(|file| {
            (
                file,
                crate::pipeline::preprocess::preprocess_hunks(&file.hunks, ignore_whitespace),
            )
        })
        .collect();

    for (file, hunks) in &prepared {
        let items: Vec<DiffWalkItem<'_>> = walk_diff(hunks).collect();
        for region in change_regions(&items) {
            let definitions = |added: bool| -> Vec<(&'static str, String, &str)> {
                region
                    .iter()
                    .filter_map(|item| match item.kind {
                        DiffWalkKind::Line(DiffLine::Added(content)) if added => Some(content),
                        DiffWalkKind::Line(DiffLine::Removed(content)) if !added => Some(content),
                        _ => None,
                    })
                    .filter(|content| content.len() <= MAX_LINE_BYTES_FOR_TOKEN_DIFF)
                    .filter_map(|content| {
                        let (kind, name) =
                            crate::definition::definition_in_line(&file.path, content)?;
                        Some((kind, name, content.as_str()))
                    })
                    .collect()
            };
            let (removed, added) = (definitions(false), definitions(true));
            if let ([(old_kind, old, old_line)], [(new_kind, new, new_line)]) =
                (removed.as_slice(), added.as_slice())
                && old_kind == new_kind
                && old != new
                && renames_line(old_line, old, new) == *new_line
            {
                old_to_new
                    .entry(old.clone())
                    .or_default()
                    .insert(new.clone());
                new_to_old
                    .entry(new.clone())
                    .or_default()
                    .insert(old.clone());
            }
        }
    }

    let mut renames: BTreeMap<String, String> = old_to_new
        .into_iter()
        .filter(|(_, news)| news.len() == 1)
        .filter_map(|(old, news)| Some((old, news.into_iter().next()?)))
        .filter(|(_, new)| new_to_old.get(new).is_some_and(|olds| olds.len() == 1))
        .collect();
    if renames.is_empty() {
        return PrSubstitutions::default();
    }

    let mut survivors: HashSet<String> = HashSet::new();
    for (_, hunks) in &prepared {
        for line in hunks.iter().flat_map(|hunk| &hunk.lines) {
            let (content, keeps_old_names, keeps_new_names) = match line {
                DiffLine::Context(content) => (content, true, true),
                DiffLine::Added(content) => (content, true, false),
                DiffLine::Removed(content) => (content, false, true),
                DiffLine::Header(_) => continue,
            };
            if content.len() > MAX_LINE_BYTES_FOR_TOKEN_DIFF {
                continue;
            }
            for token in tokenize_for_diff(content) {
                if keeps_old_names && renames.contains_key(token) {
                    survivors.insert(token.to_string());
                }
                if keeps_new_names && new_to_old.contains_key(token) {
                    for old in &new_to_old[token] {
                        survivors.insert(old.clone());
                    }
                }
            }
        }
    }
    renames.retain(|old, _| !survivors.contains(old));
    PrSubstitutions { renames }
}

fn change_regions<'a, 'b>(items: &'b [DiffWalkItem<'a>]) -> Vec<&'b [DiffWalkItem<'a>]> {
    let is_change = |item: &DiffWalkItem<'_>| {
        matches!(
            item.kind,
            DiffWalkKind::Line(DiffLine::Added(_) | DiffLine::Removed(_))
        )
    };
    let mut regions = Vec::new();
    let mut start = None;
    for (index, item) in items.iter().enumerate() {
        match (is_change(item), start) {
            (true, None) => start = Some(index),
            (false, Some(begin)) => {
                regions.push(&items[begin..index]);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        regions.push(&items[begin..]);
    }
    regions
}

/// `line` with every `old` identifier token replaced by `new`.
fn renames_line(line: &str, old: &str, new: &str) -> String {
    tokenize_for_diff(line)
        .into_iter()
        .map(|token| if token == old { new } else { token })
        .collect()
}

fn defines_any(file_path: &str, content: &str, names: &HashSet<&str>) -> bool {
    crate::definition::definition_in_line(file_path, content)
        .is_some_and(|(_, name)| names.contains(name.as_str()))
}

/// Simple token diff: align old and new tokens and find substitution pairs.
/// Returns pairs of (old_token, new_token) that differ at the same position.
fn token_diff<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(&'a str, &'a str)> {
    // Build LCS table for alignment
    let m = old.len();
    let n = new.len();
    if m == 0 || n == 0 {
        return Vec::new();
    }

    // For short sequences, use simple positional alignment
    // For longer, use a greedy approach matching common tokens
    let mut result = Vec::new();

    // Use Myers-like approach: find common subsequence, then pair the gaps
    let lcs = lcs_indices(old, new);

    let mut oi = 0;
    let mut ni = 0;
    let mut li = 0;

    while oi < m || ni < n {
        if li < lcs.len() {
            let (lo, ln) = lcs[li];
            // Pair up tokens before the next LCS match
            let old_gap = &old[oi..lo];
            let new_gap = &new[ni..ln];
            let pairs = pair_gaps(old_gap, new_gap);
            result.extend(pairs);
            oi = lo + 1;
            ni = ln + 1;
            li += 1;
        } else {
            // Remaining tokens after last LCS match
            let old_gap = &old[oi..];
            let new_gap = &new[ni..];
            let pairs = pair_gaps(old_gap, new_gap);
            result.extend(pairs);
            break;
        }
    }

    result
}

/// Find LCS indices (index in old, index in new)
fn lcs_indices<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(usize, usize)> {
    let m = old.len();
    let n = new.len();

    // The DP table is m*n cells allocated up front. One minified line tokenizes
    // into tens of thousands of tokens, which is gigabytes and seconds of work
    // on the drawing thread — give up on the word diff instead.
    if m == 0 || n == 0 || m.saturating_mul(n) > MAX_LCS_CELLS {
        return Vec::new();
    }

    // Standard LCS DP — flat 1D array for single allocation and cache efficiency
    let row = n + 1;
    let mut dp = vec![0u16; (m + 1) * row];
    for i in 1..=m {
        for j in 1..=n {
            dp[i * row + j] = if old[i - 1] == new[j - 1] {
                dp[(i - 1) * row + (j - 1)] + 1
            } else {
                dp[(i - 1) * row + j].max(dp[i * row + (j - 1)])
            };
        }
    }

    // Backtrack
    let mut indices = Vec::new();
    let mut i = m;
    let mut j = n;
    while i > 0 && j > 0 {
        if old[i - 1] == new[j - 1] {
            indices.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[(i - 1) * row + j] >= dp[i * row + (j - 1)] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    indices.reverse();
    indices
}

/// Pair up tokens in gaps between LCS matches.
/// Returns (old_token, new_token) for identifier pairs.
fn pair_gaps<'a>(old_gap: &[&'a str], new_gap: &[&'a str]) -> Vec<(&'a str, &'a str)> {
    let mut result = Vec::new();
    // Filter to identifier tokens only for pairing
    let old_ids: Vec<&'a str> = old_gap
        .iter()
        .copied()
        .filter(|t| is_identifier(t))
        .collect();
    let new_ids: Vec<&'a str> = new_gap
        .iter()
        .copied()
        .filter(|t| is_identifier(t))
        .collect();

    // Simple 1:1 pairing by position
    for (o, n) in old_ids.iter().zip(new_ids.iter()) {
        if o != n {
            result.push((*o, *n));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moved::MovedCodeMap;
    use crate::pipeline::annotate::annotate_diff;
    use crate::types::{DiffHunk, DiffLine};

    fn make_hunk(header: &str, lines: Vec<DiffLine>) -> DiffHunk {
        DiffHunk {
            header: header.to_string(),
            lines,
        }
    }

    fn annotate_simple(hunks: &[DiffHunk]) -> AnnotatedDiff {
        annotate_diff(
            hunks,
            &MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "test.rs",
            false,
            None,
        )
    }

    fn file(path: &str, patch: &str) -> crate::types::DiffFile {
        crate::types::DiffFile::from_patch(path, patch, "modified")
    }

    fn renamed_definition_and_caller() -> Vec<crate::types::DiffFile> {
        vec![
            file(
                "src/core.rs",
                "@@ -1,3 +1,3 @@\n-pub fn load_config() -> Config {\n+pub fn read_config() -> Config {\n     Config::default()\n }",
            ),
            file(
                "src/main.rs",
                "@@ -1,4 +1,4 @@\n fn main() {\n-    let config = load_config();\n+    let config = read_config();\n-    run(load_config());\n+    run(read_config());\n }",
            ),
        ]
    }

    fn pr_pairs(files: &[crate::types::DiffFile]) -> Vec<(String, String)> {
        detect_pr_substitutions(files, false)
            .pairs()
            .map(|(old, new)| (old.to_string(), new.to_string()))
            .collect()
    }

    #[test]
    fn pr_substitutions_come_from_a_renamed_definition() {
        assert_eq!(
            pr_pairs(&renamed_definition_and_caller()),
            vec![("load_config".to_string(), "read_config".to_string())]
        );
    }

    #[test]
    fn repeated_literal_or_argument_changes_are_not_pr_substitutions() {
        let files = vec![file(
            "src/flags.rs",
            "@@ -1,4 +1,4 @@\n-    set_enabled(true);\n+    set_enabled(false);\n-    retry(3);\n+    retry(5);\n-    set_enabled(true);\n+    set_enabled(false);\n-    retry(3);\n+    retry(5);",
        )];
        assert!(pr_pairs(&files).is_empty());
    }

    #[test]
    fn replacing_a_definition_with_a_different_one_is_not_a_pr_substitution() {
        let files = vec![
            file(
                "src/core.rs",
                "@@ -1,1 +1,1 @@\n-pub fn parse_v1(input: &str) -> Config {\n+pub fn parse_v2(bytes: &[u8]) -> Config {",
            ),
            file(
                "src/main.rs",
                "@@ -1,1 +1,1 @@\n-    let config = parse_v1(&raw);\n+    let config = parse_v2(&raw);",
            ),
        ];
        assert!(pr_pairs(&files).is_empty());
    }

    #[test]
    fn renamed_binding_is_a_pr_substitution_only_when_the_line_is_otherwise_the_same() {
        let renamed = vec![file(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-const LIMIT: usize = 10;\n+const MAX_ITEMS: usize = 10;\n-    take(LIMIT);\n+    take(MAX_ITEMS);",
        )];
        let changed_value = vec![file(
            "src/lib.rs",
            "@@ -1,2 +1,2 @@\n-const LIMIT: usize = 10;\n+const MAX_ITEMS: usize = 20;\n-    take(LIMIT);\n+    take(MAX_ITEMS);",
        )];
        assert_eq!(pr_pairs(&renamed).len(), 1);
        assert!(pr_pairs(&changed_value).is_empty());
    }

    #[test]
    fn old_name_still_used_elsewhere_is_not_a_pr_substitution() {
        let mut files = renamed_definition_and_caller();
        files.push(file(
            "src/other.rs",
            "@@ -1,2 +1,3 @@\n fn other() {\n+    let unchanged = 1;\n     load_config();",
        ));
        assert!(pr_pairs(&files).is_empty());
    }

    #[test]
    fn substitution_lines_cover_callers_but_not_the_renamed_definition() {
        let files = renamed_definition_and_caller();
        let subs = detect_pr_substitutions(&files, false);

        assert!(
            subs.substitution_lines(&files[0].path, &files[0].hunks)
                .is_empty()
        );
        let caller_lines = subs.substitution_lines(&files[1].path, &files[1].hunks);
        let changed: HashSet<usize> = crate::types::walk_diff(&files[1].hunks)
            .filter(|item| {
                matches!(
                    item.kind,
                    crate::types::DiffWalkKind::Line(
                        crate::types::DiffLine::Added(_) | crate::types::DiffLine::Removed(_)
                    )
                )
            })
            .map(|item| item.diff_idx)
            .collect();
        assert_eq!(caller_lines, changed);
    }

    #[test]
    fn very_large_prs_skip_pr_substitutions() {
        let mut files = renamed_definition_and_caller();
        let mut patch = format!(
            "@@ -1,{0} +1,{0} @@\n",
            MAX_PR_CHANGED_LINES_FOR_SUBSTITUTIONS / 2
        );
        for i in 0..MAX_PR_CHANGED_LINES_FOR_SUBSTITUTIONS / 2 {
            patch.push_str(&format!("-let a{i} = 1;\n+let a{i} = 2;\n"));
        }
        files.push(file("src/bulk.rs", &patch));
        assert!(pr_pairs(&files[..2]).len() == 1);
        assert!(pr_pairs(&files).is_empty());
    }

    #[test]
    fn caller_line_with_another_edit_is_not_a_substitution_line() {
        let mut files = renamed_definition_and_caller();
        files[1] = file(
            "src/main.rs",
            "@@ -1,3 +1,3 @@\n fn main() {\n-    let config = load_config();\n+    let config = read_config().with_env();\n }",
        );
        let subs = detect_pr_substitutions(&files, false);
        assert!(
            subs.substitution_lines(&files[1].path, &files[1].hunks)
                .is_empty()
        );
    }

    /// Every size guard on this path counts *lines*, so a minified bundle —
    /// one line holding tens of kilobytes — walks straight through them and
    /// allocates an O(tokens²) table on the UI thread.
    #[test]
    fn a_single_very_long_line_does_not_blow_up_annotation() {
        let long_line: String = (0..2_000)
            .map(|i| format!("var_{i}=({i}+1);"))
            .collect::<String>();
        let mut changed = long_line.clone();
        changed.push_str("var_x=1;");
        let hunks = vec![make_hunk(
            "@@ -1,1 +1,1 @@",
            vec![DiffLine::Removed(long_line), DiffLine::Added(changed)],
        )];

        let started = std::time::Instant::now();
        let annotated = annotate_simple(&hunks);
        let _ = detect_substitutions(&annotated);
        let elapsed = started.elapsed();

        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "annotating one long line took {elapsed:?}"
        );
    }

    #[test]
    fn detects_variable_rename() {
        let hunks = vec![make_hunk(
            "@@ -1,3 +1,3 @@",
            vec![
                DiffLine::Removed("let oldName = foo(oldName);".into()),
                DiffLine::Removed("println!(oldName);".into()),
                DiffLine::Added("let newName = foo(newName);".into()),
                DiffLine::Added("println!(newName);".into()),
            ],
        )];
        let annotated = annotate_simple(&hunks);
        let subs = detect_substitutions(&annotated);

        assert_eq!(subs.len(), 1);
        assert!(
            subs[0]
                .pairs
                .contains(&("oldName".to_string(), "newName".to_string()))
        );
    }

    #[test]
    fn no_substitution_for_single_occurrence() {
        let hunks = vec![make_hunk(
            "@@ -1,2 +1,2 @@",
            vec![
                DiffLine::Removed("let x = foo();".into()),
                DiffLine::Added("let y = bar();".into()),
            ],
        )];
        let annotated = annotate_simple(&hunks);
        let subs = detect_substitutions(&annotated);

        // "x"→"y" and "foo"→"bar" each appear only once → no detection
        assert!(subs.is_empty());
    }

    #[test]
    fn no_false_positive_when_tokens_exist_in_context() {
        // Scenario: struct fields Name and Address both exist in context lines.
        // The removed lines also contain Name, and added lines contain Address.
        // Position-based pairing detects Name→Address 2+ times, but this is NOT
        // a rename because Name still exists (context) and Address already existed (context).
        let hunks = vec![make_hunk(
            "@@ -1,6 +1,6 @@",
            vec![
                DiffLine::Context("    name: Name,".into()),
                DiffLine::Context("    address: Address,".into()),
                DiffLine::Removed("    field_a: Name,".into()),
                DiffLine::Removed("    field_b: Name,".into()),
                DiffLine::Added("    field_a: Address,".into()),
                DiffLine::Added("    field_b: Address,".into()),
            ],
        )];
        let annotated = annotate_simple(&hunks);
        let subs = detect_substitutions(&annotated);

        // Name→Address should NOT be detected: both tokens exist in context lines
        assert!(
            subs.is_empty()
                || subs.iter().all(|s| !s
                    .pairs
                    .contains(&("Name".to_string(), "Address".to_string()))),
            "False positive: Name→Address detected but both exist in context lines. Got: {:?}",
            subs,
        );
    }

    #[test]
    fn detects_multiple_renames() {
        let hunks = vec![make_hunk(
            "@@ -1,4 +1,4 @@",
            vec![
                DiffLine::Removed("let alpha = beta(alpha);".into()),
                DiffLine::Removed("let gamma = beta(gamma);".into()),
                DiffLine::Added("let ALPHA = BETA(ALPHA);".into()),
                DiffLine::Added("let GAMMA = BETA(GAMMA);".into()),
            ],
        )];
        let annotated = annotate_simple(&hunks);
        let subs = detect_substitutions(&annotated);

        assert_eq!(subs.len(), 1);
        // beta→BETA appears 2 times
        assert!(
            subs[0]
                .pairs
                .contains(&("beta".to_string(), "BETA".to_string()))
        );
    }
    fn reference_detect_substitutions(annotated: &AnnotatedDiff) -> Vec<SubstitutionDetection> {
        // Skip for very large diffs (LCS is O(m*n))
        if annotated.lines.len() > 2000 {
            return Vec::new();
        }
        // A line count says nothing about a minified file, where one line is the
        // whole bundle.
        if annotated
            .lines
            .iter()
            .any(|line| line.content.len() > MAX_LINE_BYTES_FOR_TOKEN_DIFF)
        {
            return Vec::new();
        }
        // Collect tokens from non-removed lines (Context + Added) and non-added lines (Context + Removed).
        // A genuine rename has old only in Removed lines and new only in Added lines.
        let mut non_removed_tokens: HashSet<&str> = HashSet::new();
        let mut non_added_tokens: HashSet<&str> = HashSet::new();
        for line in &annotated.lines {
            match line.kind {
                AnnotatedLineKind::Context => {
                    for tok in tokenize_for_diff(&line.content) {
                        if is_identifier(tok) {
                            non_removed_tokens.insert(tok);
                            non_added_tokens.insert(tok);
                        }
                    }
                }
                AnnotatedLineKind::Added => {
                    for tok in tokenize_for_diff(&line.content) {
                        if is_identifier(tok) {
                            non_removed_tokens.insert(tok);
                        }
                    }
                }
                AnnotatedLineKind::Removed => {
                    for tok in tokenize_for_diff(&line.content) {
                        if is_identifier(tok) {
                            non_added_tokens.insert(tok);
                        }
                    }
                }
                _ => {}
            }
        }

        let mut results = Vec::new();

        for (block_idx, block) in annotated.paired_blocks.iter().enumerate() {
            let rem_start = block.start;
            let add_start = block.start + block.removed_count;
            let pair_count = block.removed_count.min(block.added_count);

            if pair_count == 0 {
                continue;
            }

            // Count (old_token → new_token) occurrences across all paired lines
            let mut subs: HashMap<(String, String), usize> = HashMap::new();

            for i in 0..pair_count {
                let rem_line = &annotated.lines[rem_start + i];
                let add_line = &annotated.lines[add_start + i];

                if rem_line.kind != AnnotatedLineKind::Removed
                    || add_line.kind != AnnotatedLineKind::Added
                {
                    continue;
                }

                let old_tokens = tokenize_for_diff(&rem_line.content);
                let new_tokens = tokenize_for_diff(&add_line.content);

                // Use LCS-like approach: find matching tokens, then the differing ones are substitutions
                let diffs = token_diff(&old_tokens, &new_tokens);
                for (old_tok, new_tok) in diffs {
                    // Only count identifier tokens (not whitespace or punctuation)
                    if is_identifier(old_tok) && is_identifier(new_tok) && old_tok != new_tok {
                        *subs
                            .entry((old_tok.to_string(), new_tok.to_string()))
                            .or_insert(0) += 1;
                    }
                }
            }

            // Keep pairs that appear 2+ times and represent genuine renames:
            // old must not exist in Context/Added (would mean it survives in new version),
            // new must not exist in Context/Removed (would mean it already existed in old version).
            let mut pairs: Vec<(String, String)> = subs
                .into_iter()
                .filter(|(_, count)| *count >= 2)
                .map(|(pair, _)| pair)
                .filter(|(old, new)| {
                    !non_removed_tokens.contains(old.as_str())
                        && !non_added_tokens.contains(new.as_str())
                })
                .collect();
            pairs.sort();

            if !pairs.is_empty() {
                results.push(SubstitutionDetection {
                    block_index: block_idx,
                    pairs,
                });
            }
        }

        results
    }

    #[test]
    fn substitutions_match_reference_for_late_candidates_and_global_collisions() {
        for (old, new) in [("old_name", "new_name"), ("古い名前", "新しい名前")] {
            for collision in [
                "none",
                "context_old",
                "added_old",
                "removed_new",
                "another_rename",
            ] {
                let mut hunks = vec![
                    make_hunk(
                        "@@ -1 +1 @@",
                        vec![
                            DiffLine::Removed("let first = value;".into()),
                            DiffLine::Added("let other = value;".into()),
                        ],
                    ),
                    make_hunk(
                        "@@ -20 +20 @@",
                        vec![
                            DiffLine::Removed(format!("let {old} = helper({old});")),
                            DiffLine::Added(format!("let {new} = helper({new});")),
                        ],
                    ),
                ];
                let suffix = match collision {
                    "context_old" => vec![DiffLine::Context(format!("consume({old});"))],
                    "added_old" => vec![DiffLine::Added(format!("consume({old});"))],
                    "removed_new" => vec![DiffLine::Removed(format!("consume({new});"))],
                    "another_rename" => vec![
                        DiffLine::Removed("let previous = helper(previous);".into()),
                        DiffLine::Added("let following = helper(following);".into()),
                    ],
                    _ => vec![DiffLine::Context("neutral();".into())],
                };
                hunks.push(make_hunk("@@ -40 +40 @@", suffix));
                let annotated = annotate_simple(&hunks);
                let actual = detect_substitutions(&annotated);
                let expected = reference_detect_substitutions(&annotated);
                assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
                if collision == "none" || collision == "another_rename" {
                    assert!(
                        actual
                            .iter()
                            .any(|s| s.pairs.contains(&(old.into(), new.into())))
                    );
                }
            }
        }
        for count in [2000, 2001] {
            let mut lines = (0..count - 3)
                .map(|n| DiffLine::Context(format!("context_{n}();")))
                .collect::<Vec<_>>();
            lines.push(DiffLine::Removed("let old_name = helper(old_name);".into()));
            lines.push(DiffLine::Added("let new_name = helper(new_name);".into()));
            let annotated = annotate_simple(&[make_hunk("@@ -1 +1 @@", lines)]);
            assert_eq!(annotated.lines.len(), count);
            assert_eq!(
                format!("{:?}", detect_substitutions(&annotated)),
                format!("{:?}", reference_detect_substitutions(&annotated))
            );
        }
        for bytes in [4096, 4097] {
            let pad = |s: &str| format!("{s}{}", " ".repeat(bytes - s.len()));
            let annotated = annotate_simple(&[make_hunk(
                "@@ -1 +1 @@",
                vec![
                    DiffLine::Removed(pad("let old_name = helper(old_name);")),
                    DiffLine::Added(pad("let new_name = helper(new_name);")),
                ],
            )]);
            assert_eq!(
                format!("{:?}", detect_substitutions(&annotated)),
                format!("{:?}", reference_detect_substitutions(&annotated))
            );
        }
        let mut no_blocks = annotate_simple(&[make_hunk(
            "@@ -1 +1 @@",
            vec![DiffLine::Context("context();".into())],
        )]);
        no_blocks.paired_blocks.clear();
        assert!(detect_substitutions(&no_blocks).is_empty());
    }
}
