use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::moved::MovedCodeMap;
use crate::pipeline::ci::{CiAnnotation, CiAnnotationMap};
use crate::types::{
    CommentThread, DiffHunk, DiffLine, DiffWalkItem, DiffWalkKind, PendingReviewComment, walk_diff,
};

use super::types::{
    AlignedRow, AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance, PairedBlock,
};

/// Pair removed/added lines within a contiguous block for word-diff.
///
/// Returns removed lines first, then added lines.
/// Each entry has an optional paired counterpart (for word-diff emphasis)
/// when the similarity ratio >= 0.5.
pub fn pair_lines_in_block<'a>(
    removed: &'a [&'a str],
    added: &'a [&'a str],
) -> Vec<PairedLine<'a>> {
    pair_lines_with_alignment(removed, added).0
}

fn pair_lines_with_alignment<'a>(
    removed: &'a [&'a str],
    added: &'a [&'a str],
) -> (Vec<PairedLine<'a>>, Vec<AlignedRow>) {
    let mut result = Vec::with_capacity(removed.len() + added.len());

    // Skip word-diff pairing for large blocks (O(n²) per-line comparisons), and
    // for blocks holding a line long enough to be a minified bundle.
    let has_oversized_line = removed
        .iter()
        .chain(added.iter())
        .any(|line| line.len() > crate::pipeline::substitution::MAX_LINE_BYTES_FOR_TOKEN_DIFF);
    if removed.len() > 100 || added.len() > 100 || has_oversized_line {
        for rem in removed {
            result.push(PairedLine {
                side: PairedSide::Removed,
                content: rem,
                paired: None,
            });
        }
        for add in added {
            result.push(PairedLine {
                side: PairedSide::Added,
                content: add,
                paired: None,
            });
        }
        return (result, Vec::new());
    }

    let (removed_pairs, added_pairs) = align_lines_in_block(removed, added);
    let aligned_rows = build_aligned_rows(&removed_pairs, added.len());

    for (j, rem) in removed.iter().enumerate() {
        let paired = removed_pairs[j].map(|idx| added[idx]);
        result.push(PairedLine {
            side: PairedSide::Removed,
            content: rem,
            paired,
        });
    }

    for (j, add) in added.iter().enumerate() {
        let paired = added_pairs[j].map(|idx| removed[idx]);
        result.push(PairedLine {
            side: PairedSide::Added,
            content: add,
            paired,
        });
    }

    (result, aligned_rows)
}

/// Build monotonically ordered side-by-side `(removed_offset, added_offset)`
/// slots so paired lines sit on the same horizontal row.
fn build_aligned_rows(removed_pairs: &[Option<usize>], added_count: usize) -> Vec<AlignedRow> {
    let pairs: Vec<(usize, usize)> = removed_pairs
        .iter()
        .enumerate()
        .filter_map(|(r, a)| a.map(|a| (r, a)))
        .collect();
    let anchors = longest_monotonic_pairs(&pairs);

    let mut rows = Vec::with_capacity(removed_pairs.len().max(added_count));
    let mut r_cur = 0usize;
    let mut a_cur = 0usize;

    for (r, a) in anchors {
        let dr = r - r_cur;
        let da = a - a_cur;
        for k in 0..dr.max(da) {
            rows.push(((k < dr).then_some(r_cur + k), (k < da).then_some(a_cur + k)));
        }
        rows.push((Some(r), Some(a)));
        r_cur = r + 1;
        a_cur = a + 1;
    }

    let dr = removed_pairs.len() - r_cur;
    let da = added_count - a_cur;
    for k in 0..dr.max(da) {
        rows.push(((k < dr).then_some(r_cur + k), (k < da).then_some(a_cur + k)));
    }

    rows
}

fn longest_monotonic_pairs(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let n = pairs.len();
    let mut dp = vec![1usize; n];
    let mut prev = vec![None; n];
    let mut best_end = 0usize;

    for i in 0..n {
        for j in 0..i {
            if pairs[j].1 < pairs[i].1 && dp[j] + 1 > dp[i] {
                dp[i] = dp[j] + 1;
                prev[i] = Some(j);
            }
        }
        if dp[i] > dp[best_end] {
            best_end = i;
        }
    }

    let mut result = Vec::with_capacity(dp[best_end]);
    let mut cur = Some(best_end);
    while let Some(idx) = cur {
        result.push(pairs[idx]);
        cur = prev[idx];
    }
    result.reverse();
    result
}

struct PairingLine<'a> {
    raw: &'a str,
    normalized: String,
    tokens: OnceCell<Vec<&'a str>>,
    identifiers: OnceCell<HashSet<&'a str>>,
}

impl<'a> PairingLine<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            normalized: normalize_line(raw),
            tokens: OnceCell::new(),
            identifiers: OnceCell::new(),
        }
    }

    fn tokens(&self) -> &[&'a str] {
        self.tokens
            .get_or_init(|| super::tokenize::tokenize_for_diff(self.raw))
    }

    fn identifiers(&self) -> &HashSet<&'a str> {
        self.identifiers.get_or_init(|| {
            self.tokens()
                .iter()
                .copied()
                .filter(|token| {
                    !token.is_empty() && token.chars().all(|c| c.is_alphanumeric() || c == '_')
                })
                .collect()
        })
    }
}

fn align_lines_in_block(
    removed: &[&str],
    added: &[&str],
) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let mut removed_pairs = vec![None; removed.len()];
    let mut added_pairs = vec![None; added.len()];
    if removed.is_empty() || added.is_empty() {
        return (removed_pairs, added_pairs);
    }
    let removed: Vec<_> = removed.iter().map(|line| PairingLine::new(line)).collect();
    let added: Vec<_> = added.iter().map(|line| PairingLine::new(line)).collect();

    for (rem_idx, add_idx) in unique_anchor_pairs(&removed, &added) {
        removed_pairs[rem_idx] = Some(add_idx);
        added_pairs[add_idx] = Some(rem_idx);
    }

    let unmatched_removed: Vec<usize> = removed_pairs
        .iter()
        .enumerate()
        .filter_map(|(idx, pair)| if pair.is_none() { Some(idx) } else { None })
        .collect();
    let unmatched_added: Vec<usize> = added_pairs
        .iter()
        .enumerate()
        .filter_map(|(idx, pair)| if pair.is_none() { Some(idx) } else { None })
        .collect();

    let mut candidates = Vec::new();
    for &rem_idx in &unmatched_removed {
        for &add_idx in &unmatched_added {
            let score = line_pair_score(&removed[rem_idx], &added[add_idx]);
            if score > 0.0 {
                candidates.push((score, rem_idx, add_idx));
            }
        }
    }
    drop(removed);
    drop(added);
    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    for (_, rem_idx, add_idx) in candidates {
        if removed_pairs[rem_idx].is_none() && added_pairs[add_idx].is_none() {
            removed_pairs[rem_idx] = Some(add_idx);
            added_pairs[add_idx] = Some(rem_idx);
        }
    }

    (removed_pairs, added_pairs)
}

fn unique_anchor_pairs(
    removed: &[PairingLine<'_>],
    added: &[PairingLine<'_>],
) -> Vec<(usize, usize)> {
    let mut removed_positions: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut added_positions: HashMap<&str, Vec<usize>> = HashMap::new();

    for (idx, line) in removed.iter().enumerate() {
        removed_positions
            .entry(line.normalized.as_str())
            .or_default()
            .push(idx);
    }
    for (idx, line) in added.iter().enumerate() {
        added_positions
            .entry(line.normalized.as_str())
            .or_default()
            .push(idx);
    }

    let mut candidates = Vec::new();
    for (line, rems) in removed_positions {
        let Some(adds) = added_positions.get(line) else {
            continue;
        };
        if rems.len() == 1 && adds.len() == 1 {
            candidates.push((rems[0], adds[0]));
        }
    }
    candidates
}

fn line_pair_score(removed: &PairingLine<'_>, added: &PairingLine<'_>) -> f32 {
    if removed.normalized == added.normalized {
        return 1.0;
    }

    let (shorter, longer) = if removed.raw.len() <= added.raw.len() {
        (removed.raw.len(), added.raw.len())
    } else {
        (added.raw.len(), removed.raw.len())
    };
    let shared_edges = shared_edge_bytes(&removed.normalized, &added.normalized);
    let shorter_normalized = removed.normalized.len().min(added.normalized.len());
    let edge_score =
        if shorter_normalized > 0 && shared_edges >= 12 && shared_edges * 2 >= shorter_normalized {
            shared_edges as f32 / shorter_normalized as f32 * 0.5
        } else {
            0.0
        };
    if longer > 0 && (shorter as f32 / longer as f32) < 0.2 {
        return edge_score;
    }

    let old_tokens = removed.tokens();
    let new_tokens = added.tokens();
    let ratio = similar::TextDiffConfig::default()
        .algorithm(similar::Algorithm::Patience)
        .diff_slices(old_tokens, new_tokens)
        .ratio();
    let overlap = identifier_overlap_score(removed.identifiers(), added.identifiers());
    let score = ratio.max(overlap).max(edge_score);
    if score >= 0.25 { score } else { 0.0 }
}

fn shared_edge_bytes(old: &str, new: &str) -> usize {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(old, new)| old == new)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(old, new)| old == new)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    prefix + suffix
}

fn normalize_line(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn identifier_overlap_score(old_ids: &HashSet<&str>, new_ids: &HashSet<&str>) -> f32 {
    if old_ids.is_empty() || new_ids.is_empty() {
        return 0.0;
    }

    let shared = old_ids.intersection(new_ids).count() as f32;
    let total = old_ids.len().max(new_ids.len()) as f32;
    shared / total
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairedSide {
    Removed,
    Added,
}

#[derive(Debug, Clone)]
pub struct PairedLine<'a> {
    pub side: PairedSide,
    pub content: &'a str,
    pub paired: Option<&'a str>,
}

pub fn is_low_importance_content(content: &str) -> bool {
    let trimmed = content.trim();
    trimmed.is_empty() || is_comment_line(trimmed) || is_import_line(trimmed)
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed == "*"
        || trimmed.starts_with("* ")
        || trimmed.starts_with("*/")
        || trimmed.starts_with("--")
        || trimmed.starts_with("\"\"\"")
        || trimmed.starts_with("'''")
}

fn is_import_line(trimmed: &str) -> bool {
    trimmed.starts_with("import ")
        || trimmed.starts_with("use ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("require(")
        || trimmed.starts_with("#include")
}

fn is_critical_pattern(trimmed: &str) -> bool {
    trimmed.starts_with("pub fn ")
        || trimmed.starts_with("pub struct ")
        || trimmed.starts_with("pub enum ")
        || trimmed.starts_with("pub trait ")
        || trimmed.starts_with("pub type ")
        || trimmed.starts_with("pub const ")
        || trimmed.starts_with("pub static ")
        || trimmed.starts_with("export function ")
        || trimmed.starts_with("export class ")
        || trimmed.starts_with("export interface ")
        || trimmed.starts_with("export type ")
        || trimmed.starts_with("export default ")
        || trimmed.starts_with("export const ")
        || trimmed.starts_with("export async ")
}

fn is_high_pattern(trimmed: &str) -> bool {
    trimmed.starts_with("if ")
        || trimmed.starts_with("} else")
        || trimmed.starts_with("else {")
        || trimmed.starts_with("match ")
        || trimmed.starts_with("for ")
        || trimmed.starts_with("while ")
        || trimmed.starts_with("loop {")
        || trimmed.starts_with("return ")
        || trimmed.ends_with("?;")
        || trimmed.contains(".unwrap()")
        || trimmed.contains("panic!(")
        || trimmed.starts_with("unsafe ")
        || trimmed.starts_with("try {")
        || trimmed.starts_with("catch ")
        || trimmed.starts_with("throw ")
}

fn classify_importance(
    content: &str,
    paired_content: Option<&str>,
    kind: AnnotatedLineKind,
) -> LineImportance {
    match kind {
        AnnotatedLineKind::Added | AnnotatedLineKind::Removed => {}
        _ => return LineImportance::High,
    }
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return LineImportance::Trivial;
    }
    if let Some(paired) = paired_content
        && trimmed == paired.trim()
    {
        return LineImportance::Trivial;
    }
    if is_comment_line(trimmed) || is_import_line(trimmed) {
        return LineImportance::Low;
    }
    if is_critical_pattern(trimmed) {
        return LineImportance::Critical;
    }
    if is_high_pattern(trimmed) {
        return LineImportance::High;
    }
    LineImportance::Medium
}

fn is_assertion_line(is_test_file: bool, trimmed: &str) -> bool {
    let call = trimmed
        .strip_prefix("self.")
        .or_else(|| trimmed.strip_prefix("this."))
        .unwrap_or(trimmed);
    let name_len = call
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(call.len());
    let name = &call[..name_len];
    let name = name.strip_prefix("debug_").unwrap_or(name);
    if name.starts_with("XCTAssert")
        || name.strip_prefix("assert").is_some_and(|rest| {
            rest.is_empty() || rest.starts_with('_') || rest.starts_with(char::is_uppercase)
        })
    {
        return true;
    }
    is_test_file
        && (call.starts_with("expect(")
            || call.starts_with("require.")
            || call.starts_with("t.Fatal")
            || call.starts_with("t.Error"))
}

fn is_public_declaration(file_path: &str, is_test_file: bool, content: &str) -> bool {
    let trimmed = content.trim();
    if is_critical_pattern(trimmed) {
        return true;
    }
    if is_test_file {
        return false;
    }
    let is_unindented = !content.starts_with([' ', '\t']);
    let extension = file_path.rsplit('.').next().unwrap_or("");
    match extension {
        "go" => {
            is_unindented
                && crate::definition::definition_in_line(file_path, trimmed)
                    .is_some_and(|(_, name)| name.starts_with(char::is_uppercase))
        }
        "py" => {
            is_unindented
                && crate::definition::definition_in_line(file_path, trimmed)
                    .is_some_and(|(_, name)| !name.starts_with('_'))
        }
        "rs" => trimmed.starts_with("pub async fn ") || trimmed.starts_with("pub unsafe fn "),
        "swift" | "kt" | "kts" | "java" => {
            trimmed.starts_with("public ") || trimmed.starts_with("open ")
        }
        _ => false,
    }
}

/// Importance of a changed line given where it sits: removing a check and
/// touching a public declaration outrank what the line's text alone suggests.
fn classify_change_importance(
    file_path: &str,
    is_test_file: bool,
    content: &str,
    paired_content: Option<&str>,
    kind: AnnotatedLineKind,
    is_moved: bool,
) -> LineImportance {
    let importance = classify_importance(content, paired_content, kind);
    if importance <= LineImportance::Low
        || !matches!(kind, AnnotatedLineKind::Added | AnnotatedLineKind::Removed)
    {
        return importance;
    }
    let removes_assertion = kind == AnnotatedLineKind::Removed
        && !is_moved
        && is_assertion_line(is_test_file, content.trim())
        && !paired_content.is_some_and(|paired| is_assertion_line(is_test_file, paired.trim()));
    if removes_assertion || is_public_declaration(file_path, is_test_file, content) {
        LineImportance::Critical
    } else {
        importance
    }
}

/// Join-based fallback for reformat blocks.
///
/// When position-based `pair_lines_in_block` yields no pairs (all `paired = None`),
/// this tries joining lines and comparing as a single unit.
///
/// Returns `Some(significance)` where the Vec has `removed.len() + added.len()` entries
/// (removed first, then added). `true` = significant (new/deleted content), `false` = reformat only.
/// Returns `None` if the joined strings are too dissimilar.
pub fn try_join_pair(removed: &[&str], added: &[&str]) -> Option<Vec<bool>> {
    // Skip for very large blocks, by line count and by line length.
    if removed.len() + added.len() > 200 {
        return None;
    }
    if removed
        .iter()
        .chain(added.iter())
        .any(|line| line.len() > crate::pipeline::substitution::MAX_LINE_BYTES_FOR_TOKEN_DIFF)
    {
        return None;
    }
    // Normalize: trim + collapse internal whitespace runs to single spaces.
    // This prevents alignment-only differences from polluting significance.
    let normalize = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
    let norm_old: Vec<String> = removed.iter().map(|s| normalize(s)).collect();
    let norm_new: Vec<String> = added.iter().map(|s| normalize(s)).collect();

    let joined_old: String = norm_old.join(" ");
    let joined_new: String = norm_new.join(" ");

    let old_tokens = super::tokenize::tokenize_for_diff(&joined_old);
    let new_tokens = super::tokenize::tokenize_for_diff(&joined_new);
    let diff = similar::TextDiffConfig::default()
        .algorithm(similar::Algorithm::Patience)
        .diff_slices(&old_tokens, &new_tokens);

    // Use token diff ratio directly — more lenient than is_word_diff_useful's
    // length ratio gate which rejects 1-to-N line expansions with shared content.
    // A ratio of 0.3 means at least 30% of tokens are shared.
    if diff.ratio() < 0.3 {
        return None;
    }

    // Compute byte ranges of Delete tokens in joined_old and Insert tokens in joined_new
    let mut delete_ranges: Vec<(usize, usize)> = Vec::new();
    let mut insert_ranges: Vec<(usize, usize)> = Vec::new();
    let mut old_pos: usize = 0;
    let mut new_pos: usize = 0;
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            similar::ChangeTag::Equal => {
                old_pos += len;
                new_pos += len;
            }
            similar::ChangeTag::Delete => {
                delete_ranges.push((old_pos, old_pos + len));
                old_pos += len;
            }
            similar::ChangeTag::Insert => {
                insert_ranges.push((new_pos, new_pos + len));
                new_pos += len;
            }
        }
    }

    // Compute each line's byte range within the joined string (using normalized lines)
    let line_ranges = |norms: &[String]| -> Vec<(usize, usize)> {
        let mut ranges = Vec::with_capacity(norms.len());
        let mut pos: usize = 0;
        for (i, norm) in norms.iter().enumerate() {
            let len = norm.len();
            ranges.push((pos, pos + len));
            pos += len;
            if i + 1 < norms.len() {
                pos += 1; // space separator
            }
        }
        ranges
    };

    let old_line_ranges = line_ranges(&norm_old);
    let new_line_ranges = line_ranges(&norm_new);

    fn has_significant_overlap(
        line_range: (usize, usize),
        change_ranges: &[(usize, usize)],
    ) -> bool {
        let (ls, le) = line_range;
        let line_len = le - ls;
        if line_len == 0 {
            return false;
        }
        let mut overlap_bytes: usize = 0;
        for &(cs, ce) in change_ranges {
            let start = cs.max(ls);
            let end = ce.min(le);
            if start < end {
                overlap_bytes += end - start;
            }
        }
        // Significant if >30% of line content is changed
        overlap_bytes * 100 > line_len * 30
    }

    let mut result = Vec::with_capacity(removed.len() + added.len());
    for r in &old_line_ranges {
        result.push(has_significant_overlap(*r, &delete_ranges));
    }
    for r in &new_line_ranges {
        result.push(has_significant_overlap(*r, &insert_ranges));
    }
    Some(result)
}

#[allow(clippy::too_many_arguments)]
pub fn annotate_diff(
    hunks: &[DiffHunk],
    moved_map: &MovedCodeMap,
    file_index: usize,
    threads: &[CommentThread],
    pending: &[PendingReviewComment],
    file_path: &str,
    hide_resolved: bool,
    ci_map: Option<&CiAnnotationMap>,
) -> AnnotatedDiff {
    annotate_diff_with_test_flag(
        hunks,
        moved_map,
        file_index,
        threads,
        pending,
        file_path,
        crate::types::is_test_file(file_path),
        hide_resolved,
        ci_map,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn annotate_diff_with_test_flag(
    hunks: &[DiffHunk],
    moved_map: &MovedCodeMap,
    file_index: usize,
    threads: &[CommentThread],
    pending: &[PendingReviewComment],
    file_path: &str,
    is_test_file: bool,
    hide_resolved: bool,
    ci_map: Option<&CiAnnotationMap>,
) -> AnnotatedDiff {
    let file_ci_annotations = ci_map.and_then(|map| map.get(file_path));
    let lookup_ci = |line_no: Option<u64>| -> Vec<CiAnnotation> {
        match (file_ci_annotations, line_no) {
            (Some(anns), Some(n)) => crate::pipeline::ci::lookup_ci_annotations(anns, n),
            _ => Vec::new(),
        }
    };

    let walk_items: Vec<_> = walk_diff(hunks).collect();
    let comment_map = build_comment_index_map(&walk_items, threads, hide_resolved);
    let pending_map = build_pending_index_map(&walk_items, pending, file_path);

    let mut paired_blocks = Vec::new();

    let mut lines = Vec::with_capacity(walk_items.len());

    let mut i = 0;
    while i < walk_items.len() {
        let wi = &walk_items[i];

        match &wi.kind {
            DiffWalkKind::HunkHeader => {
                let hunk = &hunks[wi.hunk_idx];
                lines.push(AnnotatedLine {
                    diff_idx: wi.diff_idx,
                    old_line: None,
                    new_line: None,
                    kind: AnnotatedLineKind::HunkHeader,
                    content: hunk.header.clone(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: Vec::new(),
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                });
                i += 1;
            }
            DiffWalkKind::Line(dl) => {
                match dl {
                    DiffLine::Removed(_) | DiffLine::Added(_) => {
                        // Collect the entire change region (all consecutive Removed/Added lines)
                        // to group them as removed-block then added-block, even when the raw diff
                        // interleaves them (-A +B -C +D).
                        let block_start = lines.len();
                        let region_start = i;
                        while i < walk_items.len() {
                            match &walk_items[i].kind {
                                DiffWalkKind::Line(DiffLine::Removed(_) | DiffLine::Added(_)) => {
                                    i += 1
                                }
                                _ => break,
                            }
                        }
                        let region = &walk_items[region_start..i];

                        let removed_wis: Vec<_> = region
                            .iter()
                            .filter(|w| matches!(&w.kind, DiffWalkKind::Line(DiffLine::Removed(_))))
                            .collect();
                        let added_wis: Vec<_> = region
                            .iter()
                            .filter(|w| matches!(&w.kind, DiffWalkKind::Line(DiffLine::Added(_))))
                            .collect();

                        if !removed_wis.is_empty() && !added_wis.is_empty() {
                            let removed_strs: Vec<&str> = removed_wis
                                .iter()
                                .map(|w| match &w.kind {
                                    DiffWalkKind::Line(DiffLine::Removed(s)) => s.as_str(),
                                    _ => unreachable!(),
                                })
                                .collect();
                            let added_strs: Vec<&str> = added_wis
                                .iter()
                                .map(|w| match &w.kind {
                                    DiffWalkKind::Line(DiffLine::Added(s)) => s.as_str(),
                                    _ => unreachable!(),
                                })
                                .collect();

                            let (paired, aligned_rows) =
                                pair_lines_with_alignment(&removed_strs, &added_strs);

                            // Try join-based reformat detection when:
                            // 1. All position-based pairs failed, OR
                            // 2. Line counts differ (position-based pairing is inherently incomplete)
                            let join_significance = if paired.iter().all(|p| p.paired.is_none())
                                || removed_strs.len() != added_strs.len()
                            {
                                try_join_pair(&removed_strs, &added_strs)
                            } else {
                                None
                            };

                            paired_blocks.push(PairedBlock {
                                start: block_start,
                                removed_count: removed_wis.len(),
                                added_count: added_wis.len(),
                                aligned_rows,
                            });

                            // Detect indent-only changes: all pairs differ only in leading whitespace
                            let is_indent_block = removed_strs.len() == added_strs.len()
                                && removed_strs
                                    .iter()
                                    .zip(added_strs.iter())
                                    .all(|(r, a)| r != a && r.trim_start() == a.trim_start());

                            for (j, p) in paired.iter().enumerate() {
                                let src_wi = match p.side {
                                    PairedSide::Removed => removed_wis[j],
                                    PairedSide::Added => added_wis[j - removed_wis.len()],
                                };
                                let is_moved = moved_map.is_moved(file_index, src_wi.diff_idx);
                                let ci_ann = match p.side {
                                    PairedSide::Added => lookup_ci(Some(src_wi.new_line)),
                                    PairedSide::Removed => Vec::new(),
                                };
                                let kind = match p.side {
                                    PairedSide::Removed => AnnotatedLineKind::Removed,
                                    PairedSide::Added => AnnotatedLineKind::Added,
                                };

                                // Apply join-based significance if available,
                                // but prefer position-based pairing when it succeeded
                                let (paired_content, is_reformat_significant) =
                                    if p.paired.is_some() {
                                        // Position-based pairing found a good match — use it for word-diff
                                        (p.paired.map(|s: &str| s.to_string()), false)
                                    } else if let Some(ref sig) = join_significance {
                                        let is_sig = sig[j];
                                        if is_sig {
                                            (None, true)
                                        } else {
                                            // Reformat-only line: pair with self to get base bg without emphasis
                                            (Some(p.content.to_string()), false)
                                        }
                                    } else {
                                        (None, false)
                                    };

                                let importance = classify_change_importance(
                                    file_path,
                                    is_test_file,
                                    p.content,
                                    paired_content.as_deref(),
                                    kind,
                                    is_moved,
                                );
                                lines.push(AnnotatedLine {
                                    diff_idx: src_wi.diff_idx,
                                    old_line: match p.side {
                                        PairedSide::Removed => Some(src_wi.old_line),
                                        PairedSide::Added => None,
                                    },
                                    new_line: match p.side {
                                        PairedSide::Removed => None,
                                        PairedSide::Added => Some(src_wi.new_line),
                                    },
                                    kind,
                                    content: p.content.to_string(),
                                    paired_content,
                                    is_moved,
                                    ci_annotations: ci_ann,
                                    importance,
                                    is_indent_only: is_indent_block,
                                    is_adaptive_hidden: false,
                                    is_reformat_significant,
                                    is_substitution: false,
                                });
                            }
                        } else {
                            // Pure removals or pure additions
                            for src_wi in region {
                                match &src_wi.kind {
                                    DiffWalkKind::Line(DiffLine::Removed(content)) => {
                                        let is_moved =
                                            moved_map.is_moved(file_index, src_wi.diff_idx);
                                        lines.push(AnnotatedLine {
                                            diff_idx: src_wi.diff_idx,
                                            old_line: Some(src_wi.old_line),
                                            new_line: None,
                                            kind: AnnotatedLineKind::Removed,
                                            content: content.clone(),
                                            paired_content: None,
                                            is_moved,
                                            ci_annotations: Vec::new(),
                                            importance: classify_change_importance(
                                                file_path,
                                                is_test_file,
                                                content,
                                                None,
                                                AnnotatedLineKind::Removed,
                                                is_moved,
                                            ),
                                            is_indent_only: false,
                                            is_adaptive_hidden: false,
                                            is_reformat_significant: false,
                                            is_substitution: false,
                                        });
                                    }
                                    DiffWalkKind::Line(DiffLine::Added(content)) => {
                                        let is_moved =
                                            moved_map.is_moved(file_index, src_wi.diff_idx);
                                        lines.push(AnnotatedLine {
                                            diff_idx: src_wi.diff_idx,
                                            old_line: None,
                                            new_line: Some(src_wi.new_line),
                                            kind: AnnotatedLineKind::Added,
                                            content: content.clone(),
                                            paired_content: None,
                                            is_moved,
                                            ci_annotations: lookup_ci(Some(src_wi.new_line)),
                                            importance: classify_change_importance(
                                                file_path,
                                                is_test_file,
                                                content,
                                                None,
                                                AnnotatedLineKind::Added,
                                                is_moved,
                                            ),
                                            is_indent_only: false,
                                            is_adaptive_hidden: false,
                                            is_reformat_significant: false,
                                            is_substitution: false,
                                        });
                                    }
                                    _ => unreachable!(),
                                }
                            }
                        }
                    }
                    DiffLine::Context(content) => {
                        lines.push(AnnotatedLine {
                            diff_idx: wi.diff_idx,
                            old_line: Some(wi.old_line),
                            new_line: Some(wi.new_line),
                            kind: AnnotatedLineKind::Context,
                            content: content.clone(),
                            paired_content: None,
                            is_moved: false,
                            ci_annotations: lookup_ci(Some(wi.new_line)),
                            importance: LineImportance::High,
                            is_indent_only: false,
                            is_adaptive_hidden: false,
                            is_reformat_significant: false,
                            is_substitution: false,
                        });
                        i += 1;
                    }
                    DiffLine::Header(content) => {
                        lines.push(AnnotatedLine {
                            diff_idx: wi.diff_idx,
                            old_line: None,
                            new_line: None,
                            kind: AnnotatedLineKind::Header,
                            content: content.clone(),
                            paired_content: None,
                            is_moved: false,
                            ci_annotations: Vec::new(),
                            importance: LineImportance::High,
                            is_indent_only: false,
                            is_adaptive_hidden: false,
                            is_reformat_significant: false,
                            is_substitution: false,
                        });
                        i += 1;
                    }
                }
            }
        }
    }

    pair_same_file_moved_edits(&mut lines, moved_map, file_index);

    let mut result = AnnotatedDiff {
        lines,
        paired_blocks,
        comment_map,
        pending_map,
        substitutions: Vec::new(),
    };
    result.substitutions = crate::pipeline::substitution::detect_substitutions(&result);
    result
}

/// Pair edited lines sitting inside a same-file moved-with-edits block so the
/// main diff view emphasizes only the tweaked tokens (e.g. `16` → `24`).
fn pair_same_file_moved_edits(
    lines: &mut [AnnotatedLine],
    moved_map: &MovedCodeMap,
    file_index: usize,
) {
    if moved_map.is_empty() {
        return;
    }

    let mut blocks_to_pair: Vec<(u64, u64, u64, u64)> = Vec::new();
    let mut seen_ranges: HashSet<(u64, u64)> = HashSet::new();
    for line in lines.iter() {
        if line.kind != AnnotatedLineKind::Removed {
            continue;
        }
        let Some(block) = moved_map.block(file_index, line.diff_idx) else {
            continue;
        };
        if block.partner_file_index != file_index || block.similarity_percent >= 100 {
            continue;
        }
        let Some(partner) = moved_map.partner(file_index, line.diff_idx) else {
            continue;
        };
        let Some(reverse) = moved_map.block(file_index, partner.partner_diff_idx) else {
            continue;
        };
        if seen_ranges.insert((reverse.partner_start_line, block.partner_start_line)) {
            blocks_to_pair.push((
                reverse.partner_start_line,
                reverse.partner_end_line,
                block.partner_start_line,
                block.partner_end_line,
            ));
        }
    }

    if blocks_to_pair.is_empty() {
        return;
    }

    // Collect candidate unmoved lines in a single O(N) pass, sorted by line number.
    let mut rem_candidates: Vec<(u64, usize)> = Vec::new();
    let mut add_candidates: Vec<(u64, usize)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if line.is_moved || line.paired_content.is_some() {
            continue;
        }
        match line.kind {
            AnnotatedLineKind::Removed => {
                if let Some(n) = line.old_line {
                    rem_candidates.push((n, idx));
                }
            }
            AnnotatedLineKind::Added => {
                if let Some(n) = line.new_line {
                    add_candidates.push((n, idx));
                }
            }
            _ => {}
        }
    }
    if rem_candidates.is_empty() || add_candidates.is_empty() {
        return;
    }
    rem_candidates.sort_unstable_by_key(|&(n, _)| n);
    add_candidates.sort_unstable_by_key(|&(n, _)| n);

    for (rem_start, rem_end, add_start, add_end) in blocks_to_pair {
        let r_lo = rem_candidates.partition_point(|&(n, _)| n < rem_start);
        let r_hi = rem_candidates.partition_point(|&(n, _)| n <= rem_end);
        let a_lo = add_candidates.partition_point(|&(n, _)| n < add_start);
        let a_hi = add_candidates.partition_point(|&(n, _)| n <= add_end);
        let rem_slice = &rem_candidates[r_lo..r_hi];
        let add_slice = &add_candidates[a_lo..a_hi];
        if rem_slice.is_empty()
            || add_slice.is_empty()
            || rem_slice.len() > 32
            || add_slice.len() > 32
        {
            continue;
        }

        let rem_indices: Vec<usize> = rem_slice.iter().map(|&(_, idx)| idx).collect();
        let add_indices: Vec<usize> = add_slice.iter().map(|&(_, idx)| idx).collect();

        let rem_texts: Vec<&str> = rem_indices
            .iter()
            .map(|&idx| lines[idx].content.as_str())
            .collect();
        let add_texts: Vec<&str> = add_indices
            .iter()
            .map(|&idx| lines[idx].content.as_str())
            .collect();
        let (rem_pairs, add_pairs) = align_lines_in_block(&rem_texts, &add_texts);

        let rem_updates: Vec<(usize, String)> = rem_indices
            .iter()
            .zip(rem_pairs.iter())
            .filter_map(|(&idx, paired)| {
                paired.map(|add_pos| (idx, lines[add_indices[add_pos]].content.clone()))
            })
            .collect();
        let add_updates: Vec<(usize, String)> = add_indices
            .iter()
            .zip(add_pairs.iter())
            .filter_map(|(&idx, paired)| {
                paired.map(|rem_pos| (idx, lines[rem_indices[rem_pos]].content.clone()))
            })
            .collect();

        for (idx, paired) in rem_updates {
            lines[idx].paired_content = Some(paired);
        }
        for (idx, paired) in add_updates {
            lines[idx].paired_content = Some(paired);
        }
    }
}

/// Lower changes that only apply a PR-wide rename, keeping public API visible.
pub fn apply_pr_substitutions(annotated: &mut AnnotatedDiff, substitution_lines: &HashSet<usize>) {
    for line in &mut annotated.lines {
        if matches!(
            line.kind,
            AnnotatedLineKind::Added | AnnotatedLineKind::Removed
        ) && line.importance < LineImportance::Critical
            && substitution_lines.contains(&line.diff_idx)
        {
            line.importance = line.importance.min(LineImportance::Low);
            line.is_substitution = true;
        }
    }
}

/// Mark context lines as adaptive-hidden based on change block size.
/// Small changes (1-2 lines) → keep only 2 lines of context around them.
/// Larger changes → keep all context.
pub fn apply_adaptive_context(annotated: &mut AnnotatedDiff) {
    // Pass 1: Determine change block sizes. For each context line, find the
    // nearest change block and its size.
    let n = annotated.lines.len();
    if n == 0 {
        return;
    }

    // Compute change block boundaries and sizes
    // A "change block" is a contiguous run of Added/Removed lines.
    let mut change_blocks: Vec<(usize, usize, usize)> = Vec::new(); // (start_idx, end_idx, size)
    let mut i = 0;
    while i < n {
        if matches!(
            annotated.lines[i].kind,
            AnnotatedLineKind::Added | AnnotatedLineKind::Removed
        ) {
            let start = i;
            while i < n
                && matches!(
                    annotated.lines[i].kind,
                    AnnotatedLineKind::Added | AnnotatedLineKind::Removed
                )
            {
                i += 1;
            }
            change_blocks.push((start, i, i - start));
        } else {
            i += 1;
        }
    }

    // For each context line, find the nearest change block.
    // If the nearest block is small (1-2 lines), limit context to 2 lines.
    // change_blocks is sorted by start ascending, so we use binary search.
    for (i, line) in annotated.lines.iter_mut().enumerate() {
        if line.kind != AnnotatedLineKind::Context {
            continue;
        }

        // Find the first block whose start > i
        let right_idx = change_blocks.partition_point(|&(start, _, _)| start <= i);

        let mut min_dist = usize::MAX;
        let mut nearest_size = 0;

        // Right neighbor: block at right_idx (start > i)
        if let Some(&(start, _, size)) = change_blocks.get(right_idx) {
            let dist = start - i;
            if dist < min_dist {
                min_dist = dist;
                nearest_size = size;
            }
        }

        // Left neighbor: block at right_idx - 1
        if right_idx > 0 {
            let &(_, end, size) = &change_blocks[right_idx - 1];
            let dist = if i >= end { i - end + 1 } else { 0 };
            if dist < min_dist {
                min_dist = dist;
                nearest_size = size;
            }
        }

        // Small change: only keep 2 lines of context
        if nearest_size <= 2 && min_dist > 2 {
            line.is_adaptive_hidden = true;
        }
    }
}

/// Build a map from diff_idx to indices into the `threads` slice.
fn build_comment_index_map(
    walk_items: &[DiffWalkItem<'_>],
    threads: &[CommentThread],
    hide_resolved: bool,
) -> HashMap<usize, Vec<usize>> {
    // Map line numbers to thread indices (in the original slice)
    let mut by_new_line: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut by_old_line: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut file_level: Vec<usize> = Vec::new();

    for (idx, thread) in threads.iter().enumerate() {
        if hide_resolved && (thread.is_resolved || thread.is_outdated) {
            continue;
        }
        if thread.line.is_none() && thread.original_line.is_none() {
            file_level.push(idx);
            continue;
        }
        if let Some(line) = thread.line {
            if thread.side == "RIGHT" {
                by_new_line.entry(line).or_default().push(idx);
            } else {
                by_old_line.entry(line).or_default().push(idx);
            }
        } else if let Some(orig) = thread.original_line
            && thread.side == "LEFT"
        {
            by_old_line.entry(orig).or_default().push(idx);
        }
    }

    let mut result: HashMap<usize, Vec<usize>> = HashMap::new();

    if !file_level.is_empty() {
        result.insert(usize::MAX, file_level);
    }
    if by_old_line.is_empty() && by_new_line.is_empty() {
        return result;
    }

    for wi in walk_items {
        if let DiffWalkKind::Line(dl) = wi.kind {
            match dl {
                DiffLine::Context(_) => {
                    if let Some(indices) = by_old_line.get(&wi.old_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                    if let Some(indices) = by_new_line.get(&wi.new_line) {
                        for &idx in indices {
                            let existing = result.entry(wi.diff_idx).or_default();
                            if !existing.contains(&idx) {
                                existing.push(idx);
                            }
                        }
                    }
                }
                DiffLine::Removed(_) => {
                    if let Some(indices) = by_old_line.get(&wi.old_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                }
                DiffLine::Added(_) => {
                    if let Some(indices) = by_new_line.get(&wi.new_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                }
                DiffLine::Header(_) => {}
            }
        }
    }

    result
}

/// Build a map from diff_idx to indices into the `pending` slice.
fn build_pending_index_map(
    walk_items: &[DiffWalkItem<'_>],
    pending: &[PendingReviewComment],
    file_path: &str,
) -> HashMap<usize, Vec<usize>> {
    // Collect indices of pending comments for this file
    let file_indices: Vec<usize> = pending
        .iter()
        .enumerate()
        .filter(|(_, pc)| pc.path == file_path)
        .map(|(i, _)| i)
        .collect();
    if file_indices.is_empty() {
        return HashMap::new();
    }

    let mut by_new_line: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut by_old_line: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut file_level: Vec<usize> = Vec::new();

    for &idx in &file_indices {
        let pc = &pending[idx];
        if pc.line.is_none() {
            file_level.push(idx);
            continue;
        }
        let line = pc.line.unwrap();
        if pc.side == "RIGHT" {
            by_new_line.entry(line).or_default().push(idx);
        } else {
            by_old_line.entry(line).or_default().push(idx);
        }
    }

    let mut result: HashMap<usize, Vec<usize>> = HashMap::new();

    if !file_level.is_empty() {
        result.insert(usize::MAX, file_level);
    }

    for wi in walk_items {
        if let DiffWalkKind::Line(dl) = wi.kind {
            match dl {
                DiffLine::Context(_) => {
                    if let Some(indices) = by_new_line.get(&wi.new_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                    if let Some(indices) = by_old_line.get(&wi.old_line) {
                        for &idx in indices {
                            let existing = result.entry(wi.diff_idx).or_default();
                            if !existing.contains(&idx) {
                                existing.push(idx);
                            }
                        }
                    }
                }
                DiffLine::Removed(_) => {
                    if let Some(indices) = by_old_line.get(&wi.old_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                }
                DiffLine::Added(_) => {
                    if let Some(indices) = by_new_line.get(&wi.new_line) {
                        result.entry(wi.diff_idx).or_default().extend(indices);
                    }
                }
                DiffLine::Header(_) => {}
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moved::MovedCodeMap;
    use crate::types::{DiffHunk, DiffLine};

    fn reference_pair_lines_in_block<'a>(
        removed: &'a [&'a str],
        added: &'a [&'a str],
    ) -> Vec<PairedLine<'a>> {
        let mut result = Vec::with_capacity(removed.len() + added.len());

        // Skip word-diff pairing for large blocks (O(n²) per-line comparisons), and
        // for blocks holding a line long enough to be a minified bundle.
        let has_oversized_line = removed
            .iter()
            .chain(added.iter())
            .any(|line| line.len() > crate::pipeline::substitution::MAX_LINE_BYTES_FOR_TOKEN_DIFF);
        if removed.len() > 100 || added.len() > 100 || has_oversized_line {
            for rem in removed {
                result.push(PairedLine {
                    side: PairedSide::Removed,
                    content: rem,
                    paired: None,
                });
            }
            for add in added {
                result.push(PairedLine {
                    side: PairedSide::Added,
                    content: add,
                    paired: None,
                });
            }
            return result;
        }

        let (removed_pairs, added_pairs) = reference_align_lines_in_block(removed, added);

        for (j, rem) in removed.iter().enumerate() {
            let paired = removed_pairs[j].map(|idx| added[idx]);
            result.push(PairedLine {
                side: PairedSide::Removed,
                content: rem,
                paired,
            });
        }

        for (j, add) in added.iter().enumerate() {
            let paired = added_pairs[j].map(|idx| removed[idx]);
            result.push(PairedLine {
                side: PairedSide::Added,
                content: add,
                paired,
            });
        }

        result
    }

    fn reference_align_lines_in_block(
        removed: &[&str],
        added: &[&str],
    ) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
        let mut removed_pairs = vec![None; removed.len()];
        let mut added_pairs = vec![None; added.len()];

        for (rem_idx, add_idx) in reference_unique_anchor_pairs(removed, added) {
            removed_pairs[rem_idx] = Some(add_idx);
            added_pairs[add_idx] = Some(rem_idx);
        }

        let unmatched_removed: Vec<usize> = removed_pairs
            .iter()
            .enumerate()
            .filter_map(|(idx, pair)| if pair.is_none() { Some(idx) } else { None })
            .collect();
        let unmatched_added: Vec<usize> = added_pairs
            .iter()
            .enumerate()
            .filter_map(|(idx, pair)| if pair.is_none() { Some(idx) } else { None })
            .collect();

        let mut candidates = Vec::new();
        for &rem_idx in &unmatched_removed {
            for &add_idx in &unmatched_added {
                let score = reference_line_pair_score(removed[rem_idx], added[add_idx]);
                if score > 0.0 {
                    candidates.push((score, rem_idx, add_idx));
                }
            }
        }
        candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

        for (_, rem_idx, add_idx) in candidates {
            if removed_pairs[rem_idx].is_none() && added_pairs[add_idx].is_none() {
                removed_pairs[rem_idx] = Some(add_idx);
                added_pairs[add_idx] = Some(rem_idx);
            }
        }

        (removed_pairs, added_pairs)
    }

    fn reference_unique_anchor_pairs(removed: &[&str], added: &[&str]) -> Vec<(usize, usize)> {
        let mut removed_positions: HashMap<String, Vec<usize>> = HashMap::new();
        let mut added_positions: HashMap<String, Vec<usize>> = HashMap::new();

        for (idx, line) in removed.iter().enumerate() {
            removed_positions
                .entry(reference_normalize_line(line))
                .or_default()
                .push(idx);
        }
        for (idx, line) in added.iter().enumerate() {
            added_positions
                .entry(reference_normalize_line(line))
                .or_default()
                .push(idx);
        }

        let mut candidates = Vec::new();
        for (line, rems) in removed_positions {
            let Some(adds) = added_positions.get(&line) else {
                continue;
            };
            if rems.len() == 1 && adds.len() == 1 {
                candidates.push((rems[0], adds[0]));
            }
        }
        candidates
    }

    fn reference_line_pair_score(removed: &str, added: &str) -> f32 {
        if reference_normalize_line(removed) == reference_normalize_line(added) {
            return 1.0;
        }

        let (shorter, longer) = if removed.len() <= added.len() {
            (removed.len(), added.len())
        } else {
            (added.len(), removed.len())
        };
        if longer > 0 && (shorter as f32 / longer as f32) < 0.2 {
            return 0.0;
        }

        let old_tokens = crate::pipeline::tokenize::tokenize_for_diff(removed);
        let new_tokens = crate::pipeline::tokenize::tokenize_for_diff(added);
        let ratio = similar::TextDiffConfig::default()
            .algorithm(similar::Algorithm::Patience)
            .diff_slices(&old_tokens, &new_tokens)
            .ratio();
        let overlap = reference_identifier_overlap_score(&old_tokens, &new_tokens);
        let score = ratio.max(overlap);
        if score >= 0.25 { score } else { 0.0 }
    }

    fn reference_normalize_line(line: &str) -> String {
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn reference_identifier_overlap_score(old_tokens: &[&str], new_tokens: &[&str]) -> f32 {
        let old_ids: HashSet<&str> = old_tokens
            .iter()
            .copied()
            .filter(|token| {
                !token.is_empty() && token.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
            .collect();
        let new_ids: HashSet<&str> = new_tokens
            .iter()
            .copied()
            .filter(|token| {
                !token.is_empty() && token.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
            .collect();

        if old_ids.is_empty() || new_ids.is_empty() {
            return 0.0;
        }

        let shared = old_ids.intersection(&new_ids).count() as f32;
        let total = old_ids.len().max(new_ids.len()) as f32;
        shared / total
    }

    fn paired_values<'a>(lines: &[PairedLine<'a>]) -> Vec<(PairedSide, &'a str, Option<&'a str>)> {
        lines
            .iter()
            .map(|line| (line.side, line.content, line.paired))
            .collect()
    }

    #[test]
    fn pairing_matches_reference_at_guards_and_ambiguous_matches() {
        let cases: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&["removed"], &[]),
            (&[], &["added"]),
            (&["a", "a"], &["  a", "a  "]),
            (
                &["anchor", "let old_a = 1;", "let old_b = 1;"],
                &["let new_c = 2;", "anchor", "let new_d = 2;"],
            ),
            (
                &["a変数_٣① = π_value;", "\tother();"],
                &["a変数_٣① = λ_value;", " other();"],
            ),
            (
                &["alpha\r\n beta", "\u{a0}same\u{2003}line"],
                &[" alpha beta ", "same\tline"],
            ),
        ];
        for (old, new) in cases {
            assert_eq!(
                paired_values(&pair_lines_in_block(old, new)),
                paired_values(&reference_pair_lines_in_block(old, new))
            );
        }
        for count in [100, 101] {
            let lines: Vec<_> = (0..count).map(|i| format!("identifier_{i}")).collect();
            let refs: Vec<_> = lines.iter().map(String::as_str).collect();
            assert_eq!(
                paired_values(&pair_lines_in_block(&refs, &refs)),
                paired_values(&reference_pair_lines_in_block(&refs, &refs))
            );
        }
        for bytes in [4096, 4097] {
            let line = "x".repeat(bytes);
            let refs = [line.as_str()];
            assert_eq!(
                paired_values(&pair_lines_in_block(&refs, &refs)),
                paired_values(&reference_pair_lines_in_block(&refs, &refs))
            );
        }
    }

    #[test]
    fn line_pair_scores_match_reference_exactly() {
        let lines = [
            "",
            "a",
            "  a",
            "a\t\r\n",
            "ab",
            "abcdefghij",
            "abcdefghijk",
            "([{;",
            ")};,",
            ")};,.!",
            "let α = old_value;",
            "let λ = new_value;",
            "\u{a0}same\u{2003}line",
            "same line",
            "if(value){next();}",
        ];
        let prepared: Vec<_> = lines.iter().map(|line| PairingLine::new(line)).collect();
        for old in &prepared {
            assert_eq!(old.normalized, reference_normalize_line(old.raw));
            for new in &prepared {
                assert_eq!(
                    line_pair_score(old, new),
                    reference_line_pair_score(old.raw, new.raw),
                    "{:?}/{:?}",
                    old.raw,
                    new.raw
                );
            }
        }
        let score =
            |old: &str, new: &str| line_pair_score(&PairingLine::new(old), &PairingLine::new(new));
        assert_eq!(score("([{;", ")};,"), 0.25);
        assert_eq!(score("([{;", ")};,.!"), 0.0);
        assert_eq!(score("a", "                                        a"), 1.0);
    }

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

    #[test]
    fn interleaved_removed_added_grouped_into_block() {
        // Simulate interleaved diff: -A +B -C +D
        let hunks = vec![make_hunk(
            "@@ -1,3 +1,3 @@",
            vec![
                DiffLine::Removed("old1".into()),
                DiffLine::Added("new1".into()),
                DiffLine::Removed("old2".into()),
                DiffLine::Added("new2".into()),
            ],
        )];

        let result = annotate_simple(&hunks);

        // Should be grouped: all Removed first, then all Added
        let kinds: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .map(|l| l.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Added,
                AnnotatedLineKind::Added,
            ],
            "interleaved -/+ should be grouped into removed block then added block"
        );

        // Should produce exactly one paired block
        assert_eq!(result.paired_blocks.len(), 1);
        assert_eq!(result.paired_blocks[0].removed_count, 2);
        assert_eq!(result.paired_blocks[0].added_count, 2);
    }

    #[test]
    fn already_grouped_remains_grouped() {
        // Standard diff: -A -B +C +D (already grouped)
        let hunks = vec![make_hunk(
            "@@ -1,3 +1,3 @@",
            vec![
                DiffLine::Removed("old1".into()),
                DiffLine::Removed("old2".into()),
                DiffLine::Added("new1".into()),
                DiffLine::Added("new2".into()),
            ],
        )];

        let result = annotate_simple(&hunks);

        let kinds: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .map(|l| l.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Added,
                AnnotatedLineKind::Added,
            ],
        );
        assert_eq!(result.paired_blocks.len(), 1);
    }

    #[test]
    fn context_separates_change_blocks() {
        // -A +B context -C +D → two separate blocks
        let hunks = vec![make_hunk(
            "@@ -1,5 +1,5 @@",
            vec![
                DiffLine::Removed("old1".into()),
                DiffLine::Added("new1".into()),
                DiffLine::Context("ctx".into()),
                DiffLine::Removed("old2".into()),
                DiffLine::Added("new2".into()),
            ],
        )];

        let result = annotate_simple(&hunks);

        let kinds: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .map(|l| l.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Added,
                AnnotatedLineKind::Context,
                AnnotatedLineKind::Removed,
                AnnotatedLineKind::Added,
            ],
        );
        assert_eq!(result.paired_blocks.len(), 2);
    }

    #[test]
    fn lookup_ci_returns_matching_annotations() {
        use crate::pipeline::ci::{AnnotationLevel, build_annotation_map};

        let annotations = vec![
            CiAnnotation {
                path: "src/main.rs".into(),
                start_line: 5,
                end_line: 5,
                level: AnnotationLevel::Failure,
                message: "error on line 5".into(),
                title: "lint".into(),
                check_name: "clippy".into(),
            },
            CiAnnotation {
                path: "src/main.rs".into(),
                start_line: 10,
                end_line: 15,
                level: AnnotationLevel::Warning,
                message: "warning on lines 10-15".into(),
                title: "lint".into(),
                check_name: "clippy".into(),
            },
            CiAnnotation {
                path: "src/main.rs".into(),
                start_line: 20,
                end_line: 20,
                level: AnnotationLevel::Notice,
                message: "notice on line 20".into(),
                title: "lint".into(),
                check_name: "clippy".into(),
            },
        ];
        let ci_map = build_annotation_map(annotations);

        // Build a diff with added lines at lines 5, 12, and 20
        let hunks = vec![make_hunk(
            "@@ -1,0 +1,20 @@",
            vec![
                DiffLine::Context("ctx".into()),   // new_line=1
                DiffLine::Context("ctx".into()),   // new_line=2
                DiffLine::Context("ctx".into()),   // new_line=3
                DiffLine::Context("ctx".into()),   // new_line=4
                DiffLine::Added("added5".into()),  // new_line=5
                DiffLine::Context("ctx".into()),   // new_line=6
                DiffLine::Context("ctx".into()),   // new_line=7
                DiffLine::Context("ctx".into()),   // new_line=8
                DiffLine::Context("ctx".into()),   // new_line=9
                DiffLine::Context("ctx".into()),   // new_line=10
                DiffLine::Context("ctx".into()),   // new_line=11
                DiffLine::Added("added12".into()), // new_line=12
                DiffLine::Context("ctx".into()),   // new_line=13
                DiffLine::Context("ctx".into()),   // new_line=14
                DiffLine::Context("ctx".into()),   // new_line=15
                DiffLine::Context("ctx".into()),   // new_line=16
                DiffLine::Context("ctx".into()),   // new_line=17
                DiffLine::Context("ctx".into()),   // new_line=18
                DiffLine::Context("ctx".into()),   // new_line=19
                DiffLine::Added("added20".into()), // new_line=20
            ],
        )];

        let result = annotate_diff(
            &hunks,
            &MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "src/main.rs",
            false,
            Some(&ci_map),
        );

        // Line 5: should match annotation start_line=5, end_line=5
        let line5 = result.lines.iter().find(|l| l.new_line == Some(5)).unwrap();
        assert_eq!(line5.ci_annotations.len(), 1);
        assert_eq!(line5.ci_annotations[0].message, "error on line 5");

        // Line 12: should match annotation start_line=10, end_line=15
        let line12 = result
            .lines
            .iter()
            .find(|l| l.new_line == Some(12))
            .unwrap();
        assert_eq!(line12.ci_annotations.len(), 1);
        assert_eq!(line12.ci_annotations[0].message, "warning on lines 10-15");

        // Line 20: should match annotation start_line=20, end_line=20
        let line20 = result
            .lines
            .iter()
            .find(|l| l.new_line == Some(20))
            .unwrap();
        assert_eq!(line20.ci_annotations.len(), 1);
        assert_eq!(line20.ci_annotations[0].message, "notice on line 20");

        // Line 6: should have no CI annotations
        let line6 = result.lines.iter().find(|l| l.new_line == Some(6)).unwrap();
        assert!(line6.ci_annotations.is_empty());
    }

    #[test]
    fn indent_only_detected_in_paired_block() {
        // Lines differ only in leading whitespace → is_indent_only = true
        let hunks = vec![make_hunk(
            "@@ -1,2 +1,2 @@",
            vec![
                DiffLine::Removed("  foo()".into()),
                DiffLine::Added("    foo()".into()),
            ],
        )];
        let result = annotate_simple(&hunks);
        let non_header: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .collect();
        assert!(
            non_header.iter().all(|l| l.is_indent_only),
            "all lines should be indent-only"
        );
    }

    #[test]
    fn non_indent_change_not_marked_indent_only() {
        // Lines differ in content, not just indentation
        let hunks = vec![make_hunk(
            "@@ -1,2 +1,2 @@",
            vec![
                DiffLine::Removed("foo()".into()),
                DiffLine::Added("bar()".into()),
            ],
        )];
        let result = annotate_simple(&hunks);
        let non_header: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .collect();
        assert!(
            non_header.iter().all(|l| !l.is_indent_only),
            "content changes should not be indent-only"
        );
    }

    #[test]
    fn adaptive_context_hides_far_context_for_small_change() {
        // 1 added line with 5 context lines on each side
        let hunks = vec![make_hunk(
            "@@ -1,11 +1,12 @@",
            vec![
                DiffLine::Context("ctx1".into()),
                DiffLine::Context("ctx2".into()),
                DiffLine::Context("ctx3".into()),
                DiffLine::Context("ctx4".into()),
                DiffLine::Context("ctx5".into()),
                DiffLine::Added("new_line".into()),
                DiffLine::Context("ctx6".into()),
                DiffLine::Context("ctx7".into()),
                DiffLine::Context("ctx8".into()),
                DiffLine::Context("ctx9".into()),
                DiffLine::Context("ctx10".into()),
            ],
        )];
        let mut result = annotate_simple(&hunks);
        apply_adaptive_context(&mut result);

        let hidden_count = result.lines.iter().filter(|l| l.is_adaptive_hidden).count();
        // ctx1, ctx2, ctx3 are >2 from change → hidden
        // ctx8, ctx9, ctx10 are >2 from change → hidden
        assert!(
            hidden_count > 0,
            "far context lines should be hidden for small change"
        );
        // ctx4, ctx5 are within 2 → visible
        // ctx6, ctx7 are within 2 → visible
        let visible_ctx: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind == AnnotatedLineKind::Context && !l.is_adaptive_hidden)
            .collect();
        assert!(
            visible_ctx.len() <= 4,
            "at most 4 context lines should remain visible"
        );
    }

    #[test]
    fn adaptive_context_keeps_all_for_large_change() {
        // 4 added lines with context
        let hunks = vec![make_hunk(
            "@@ -1,7 +1,11 @@",
            vec![
                DiffLine::Context("ctx1".into()),
                DiffLine::Context("ctx2".into()),
                DiffLine::Context("ctx3".into()),
                DiffLine::Added("add1".into()),
                DiffLine::Added("add2".into()),
                DiffLine::Added("add3".into()),
                DiffLine::Added("add4".into()),
                DiffLine::Context("ctx4".into()),
                DiffLine::Context("ctx5".into()),
                DiffLine::Context("ctx6".into()),
            ],
        )];
        let mut result = annotate_simple(&hunks);
        apply_adaptive_context(&mut result);

        let hidden_count = result.lines.iter().filter(|l| l.is_adaptive_hidden).count();
        assert_eq!(
            hidden_count, 0,
            "all context should be visible for large change blocks"
        );
    }

    #[test]
    fn try_join_pair_detects_significant_added_line() {
        let removed = &["  <AlertBanner filterOptions={filterOptions} />"];
        let added = &[
            "  <AlertBanner",
            "      filterOptions={filterOptions}",
            "      headerLabel=\"お知らせ\"",
            "      />",
        ];
        let result = try_join_pair(removed, added);
        assert!(result.is_some(), "should detect reformat block");
        let significance = result.unwrap();
        // removed[0]: no deleted content → not significant
        assert!(
            !significance[0],
            "removed line should not be significant (no deleted tokens)"
        );
        // added lines: only headerLabel line has new content
        assert!(!significance[1], "added[0] <AlertBanner is just reformat");
        assert!(!significance[2], "added[1] filterOptions is just reformat");
        assert!(significance[3], "added[2] headerLabel is new content");
        assert!(!significance[4], "added[3] /> is just reformat");
    }

    #[test]
    fn try_join_pair_handles_1_to_n_expansion_with_shared_content() {
        // 1-line → 5-line expansion: `ok: true` is shared, new fields are added
        // joined_old ≈ 20 chars, joined_new ≈ 70 chars → ratio ~0.29
        // try_join_pair should still detect the shared content
        let removed = &["return { ok: true };"];
        let added = &[
            "return {",
            "  ok: true,",
            "  message: \"Operation completed\",",
            "  data: response,",
            "};",
        ];
        let result = try_join_pair(removed, added);
        assert!(
            result.is_some(),
            "1-to-N expansion with shared content should not be rejected"
        );
        let sig = result.unwrap();
        // removed[0]: shares most content with added → not significant
        assert!(!sig[0], "removed line shares content with added");
        // added[0] "return {": reformat
        assert!(!sig[1], "added[0] 'return {{' is reformat");
        // added[1] "ok: true,": shared content (comma is trivial)
        assert!(!sig[2], "added[1] 'ok: true,' is shared content");
        // added[2] "message: ...": NEW content
        assert!(sig[3], "added[2] 'message' is new content");
        // added[3] "data: response,": NEW content
        assert!(sig[4], "added[3] 'data: response' is new content");
        // added[4] "};": reformat
        assert!(!sig[5], "added[4] '}}' is reformat");
    }

    #[test]
    fn try_join_pair_ignores_alignment_whitespace() {
        // Go struct field removed + alignment changed — only AccountOrganizationID is new
        let removed = &[
            "    AccountOrganizationID uuid.UUID",
            "    Location              *geo.Point",
            "    Summary               string",
            "    Contents              string",
        ];
        let added = &[
            "    Location *geo.Point",
            "    Summary  string",
            "    Contents string",
        ];
        let result = try_join_pair(removed, added);
        assert!(
            result.is_some(),
            "alignment-only changes should be detected as reformat"
        );
        let sig = result.unwrap();
        // removed[0] AccountOrganizationID: deleted content → significant
        assert!(
            sig[0],
            "removed[0] AccountOrganizationID is deleted content"
        );
        // removed[1..3]: same content, different alignment → not significant
        assert!(!sig[1], "removed[1] Location is just realigned");
        assert!(!sig[2], "removed[2] Summary is just realigned");
        assert!(!sig[3], "removed[3] Contents is just realigned");
        // added[0..2]: same content, different alignment → not significant
        assert!(!sig[4], "added[0] Location is just realigned");
        assert!(!sig[5], "added[1] Summary is just realigned");
        assert!(!sig[6], "added[2] Contents is just realigned");
    }

    #[test]
    fn try_join_pair_returns_none_for_dissimilar() {
        let removed = &["fn calculate_total(items: &[Item]) -> u64 {"];
        let added = &[
            "import { useState, useEffect } from 'react';",
            "const App = () => {",
        ];
        let result = try_join_pair(removed, added);
        assert!(result.is_none(), "dissimilar content should return None");
    }

    #[test]
    fn reformat_block_annotated_with_significance() {
        let hunks = vec![make_hunk(
            "@@ -1,1 +1,4 @@",
            vec![
                DiffLine::Removed("  <AlertBanner filterOptions={filterOptions} />".into()),
                DiffLine::Added("  <AlertBanner".into()),
                DiffLine::Added("      filterOptions={filterOptions}".into()),
                DiffLine::Added("      headerLabel=\"お知らせ\"".into()),
                DiffLine::Added("      />".into()),
            ],
        )];
        let result = annotate_simple(&hunks);
        let non_header: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .collect();
        assert_eq!(non_header.len(), 5); // 1 removed + 4 added

        // removed line: not significant
        assert_eq!(non_header[0].kind, AnnotatedLineKind::Removed);
        assert!(!non_header[0].is_reformat_significant);

        // added[0] <AlertBanner: reformat, paired with self
        assert_eq!(non_header[1].kind, AnnotatedLineKind::Added);
        assert!(!non_header[1].is_reformat_significant);
        assert!(non_header[1].paired_content.is_some());

        // added[1] filterOptions: reformat, paired with self
        assert_eq!(non_header[2].kind, AnnotatedLineKind::Added);
        assert!(!non_header[2].is_reformat_significant);
        assert!(non_header[2].paired_content.is_some());

        // added[2] headerLabel: NEW content, significant
        assert_eq!(non_header[3].kind, AnnotatedLineKind::Added);
        assert!(non_header[3].is_reformat_significant);
        assert!(non_header[3].paired_content.is_none());

        // added[3] />: reformat, paired with self
        assert_eq!(non_header[4].kind, AnnotatedLineKind::Added);
        assert!(!non_header[4].is_reformat_significant);
        assert!(non_header[4].paired_content.is_some());
    }

    #[test]
    fn reformat_block_with_partial_pair_and_new_param() {
        // 1 removed → 4 added: destructured params reformatted to multiline with new param.
        // The trailing comma on `filterOptions,` is a trivial formatting artifact,
        // only the `headerLabel,` line should be significant.
        let hunks = vec![make_hunk(
            "@@ -1,1 +1,4 @@",
            vec![
                DiffLine::Removed(
                    "export const AlertBanner = ({ filterOptions }: AlertBannerProps) => {".into(),
                ),
                DiffLine::Added("export const AlertBanner = ({".into()),
                DiffLine::Added("  filterOptions,".into()),
                DiffLine::Added("  headerLabel,".into()),
                DiffLine::Added("}: AlertBannerProps) => {".into()),
            ],
        )];
        let result = annotate_simple(&hunks);
        let non_header: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .collect();
        assert_eq!(non_header.len(), 5); // 1 removed + 4 added

        // removed line: reformat, not significant
        assert_eq!(non_header[0].kind, AnnotatedLineKind::Removed);
        assert!(!non_header[0].is_reformat_significant);

        // added[0] "export const AlertBanner = ({": reformat only
        assert_eq!(non_header[1].kind, AnnotatedLineKind::Added);
        assert!(!non_header[1].is_reformat_significant);
        assert!(non_header[1].paired_content.is_some());

        // added[1] "filterOptions,": reformat (trailing comma is trivial)
        assert_eq!(non_header[2].kind, AnnotatedLineKind::Added);
        assert!(
            !non_header[2].is_reformat_significant,
            "trailing comma should not make the line significant"
        );
        assert!(non_header[2].paired_content.is_some());

        // added[2] "headerLabel,": NEW content, significant
        assert_eq!(non_header[3].kind, AnnotatedLineKind::Added);
        assert!(non_header[3].is_reformat_significant);

        // added[3] "}: AlertBannerProps) => {": reformat only
        assert_eq!(non_header[4].kind, AnnotatedLineKind::Added);
        assert!(!non_header[4].is_reformat_significant);
        assert!(non_header[4].paired_content.is_some());
    }

    #[test]
    fn position_paired_line_keeps_word_diff_when_line_counts_differ() {
        // Bug: when a block has 1 removed + N added lines, join_significance
        // overrides successful position-based pairing, disabling word-diff.
        // The modified line (with added argument) should retain paired_content
        // so that inline diff highlighting works.
        let hunks = vec![make_hunk("@@ -1,1 +1,3 @@", vec![
            DiffLine::Removed("sendEvent(ctx, topic, broker.AtLeastOnce, false, payload); err != nil {".into()),
            DiffLine::Added("sendEvent(ctx, topic, broker.AtLeastOnce, false, payload, broker.WithTimeout(sendTimeout)); err != nil {".into()),
            DiffLine::Added("// timeout ensures stale event data is discarded".into()),
            DiffLine::Added("// after 4n seconds, downstream consumers invalidate the data".into()),
        ])];
        let result = annotate_simple(&hunks);
        let non_header: Vec<_> = result
            .lines
            .iter()
            .filter(|l| l.kind != AnnotatedLineKind::HunkHeader)
            .collect();
        assert_eq!(non_header.len(), 4); // 1 removed + 3 added

        // removed[0]: position-based pairing should succeed (high similarity with added[0])
        // and paired_content should be set for word-diff highlighting
        assert_eq!(non_header[0].kind, AnnotatedLineKind::Removed);
        assert!(
            non_header[0].paired_content.is_some(),
            "removed line should have paired_content for word-diff (position-based pairing succeeded)"
        );

        // added[0]: the modified function call line should also have paired_content
        assert_eq!(non_header[1].kind, AnnotatedLineKind::Added);
        assert!(
            non_header[1].paired_content.is_some(),
            "added line with high similarity should have paired_content for word-diff"
        );
    }

    #[test]
    fn pair_lines_in_block_uses_anchor_lines_before_matching_gaps() {
        let removed = &[
            "const prefix = buildPrefix();",
            "callLegacyHandler(userId, payload);",
            "return response;",
        ];
        let added = &[
            "const prefix = buildPrefix();",
            "return response;",
            "callModernHandler(accountId, payload);",
        ];

        let paired = pair_lines_in_block(removed, added);

        assert_eq!(paired[0].paired, Some(added[0]));
        assert_eq!(paired[1].paired, Some(added[2]));
        assert_eq!(paired[2].paired, Some(added[1]));
        assert_eq!(paired[3].paired, Some(removed[0]));
        assert_eq!(paired[4].paired, Some(removed[2]));
        assert_eq!(paired[5].paired, Some(removed[1]));
    }

    #[test]
    fn pair_lines_in_block_keeps_short_line_when_expression_expands() {
        let removed = &["let value = parse(input);"];
        let added = &[
            "let value = parse(input).unwrap_or_else(|error| report(error, context, request, source, location, retry_policy, fallback_value));",
        ];

        let paired = pair_lines_in_block(removed, added);

        assert_eq!(paired[0].paired, Some(added[0]));
        assert_eq!(paired[1].paired, Some(removed[0]));
    }

    #[test]
    fn pair_lines_in_block_does_not_pair_unrelated_expanded_expression() {
        let removed = &["let value = parse(input);"];
        let added = &[
            "let result = compute(other).unwrap_or_else(|error| report(error, context, request, source, location, retry_policy, fallback_value));",
        ];

        let paired = pair_lines_in_block(removed, added);

        assert_eq!(paired[0].paired, None);
        assert_eq!(paired[1].paired, None);
    }

    #[test]
    fn low_importance_content_detection() {
        assert!(is_low_importance_content(""));
        assert!(is_low_importance_content("   "));
        assert!(is_low_importance_content("import foo"));
        assert!(is_low_importance_content("use crate::bar;"));
        assert!(is_low_importance_content("// comment"));
        assert!(is_low_importance_content("  from os import path"));
        assert!(!is_low_importance_content("let x = 42;"));
        assert!(!is_low_importance_content("fn main() {"));
    }

    #[test]
    fn classify_importance_critical_patterns() {
        use crate::pipeline::types::LineImportance;
        let added = AnnotatedLineKind::Added;
        assert_eq!(
            classify_importance("pub fn new() -> Self {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("pub struct Config {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("pub enum State {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("pub trait Handler {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("export function handler() {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("export class Foo {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("export interface Bar {", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("export type Result =", None, added),
            LineImportance::Critical
        );
        assert_eq!(
            classify_importance("export default function", None, added),
            LineImportance::Critical
        );
    }

    #[test]
    fn classify_importance_high_patterns() {
        use crate::pipeline::types::LineImportance;
        let added = AnnotatedLineKind::Added;
        assert_eq!(
            classify_importance("if x > 0 {", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("} else {", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("match self.state {", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("for item in items {", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("while running {", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("return Err(e);", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("    let val = foo()?;", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("    x.unwrap()", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("    panic!(\"fail\")", None, added),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("unsafe { ptr::read(p) }", None, added),
            LineImportance::High
        );
    }

    #[test]
    fn classify_importance_medium_default() {
        use crate::pipeline::types::LineImportance;
        let added = AnnotatedLineKind::Added;
        assert_eq!(
            classify_importance("let x = 42;", None, added),
            LineImportance::Medium
        );
        assert_eq!(
            classify_importance("    self.count += 1;", None, added),
            LineImportance::Medium
        );
        assert_eq!(
            classify_importance("fn private_helper() {", None, added),
            LineImportance::Medium
        );
    }

    #[test]
    fn classify_importance_low_patterns() {
        use crate::pipeline::types::LineImportance;
        let added = AnnotatedLineKind::Added;
        assert_eq!(
            classify_importance("// this is a comment", None, added),
            LineImportance::Low
        );
        assert_eq!(
            classify_importance("/* block comment */", None, added),
            LineImportance::Low
        );
        assert_eq!(
            classify_importance("* continuation", None, added),
            LineImportance::Low
        );
        assert_eq!(
            classify_importance("import React from 'react';", None, added),
            LineImportance::Low
        );
        assert_eq!(
            classify_importance("use std::collections::HashMap;", None, added),
            LineImportance::Low
        );
        assert_eq!(
            classify_importance("from os import path", None, added),
            LineImportance::Low
        );
    }

    #[test]
    fn classify_importance_trivial_patterns() {
        use crate::pipeline::types::LineImportance;
        let added = AnnotatedLineKind::Added;
        assert_eq!(
            classify_importance("", None, added),
            LineImportance::Trivial
        );
        assert_eq!(
            classify_importance("   ", None, added),
            LineImportance::Trivial
        );
        assert_eq!(
            classify_importance("  let x = 1;", Some("let x = 1;"), added),
            LineImportance::Trivial
        );
    }

    #[test]
    fn classify_importance_non_change_lines_are_high() {
        use crate::pipeline::types::LineImportance;
        assert_eq!(
            classify_importance("anything", None, AnnotatedLineKind::Context),
            LineImportance::High
        );
        assert_eq!(
            classify_importance("anything", None, AnnotatedLineKind::HunkHeader),
            LineImportance::High
        );
    }
    fn change_importance(
        path: &str,
        content: &str,
        paired: Option<&str>,
        kind: AnnotatedLineKind,
        is_moved: bool,
    ) -> LineImportance {
        classify_change_importance(
            path,
            crate::types::is_test_file(path),
            content,
            paired,
            kind,
            is_moved,
        )
    }

    #[test]
    fn custom_test_flag_controls_assertion_and_public_declaration_importance() {
        assert_eq!(
            classify_change_importance(
                "qa/check.ts",
                true,
                "  expect(total).toBe(3);",
                None,
                AnnotatedLineKind::Removed,
                false,
            ),
            LineImportance::Critical
        );
        assert_eq!(
            classify_change_importance(
                "tests/api.go",
                false,
                "func ExportedHelper() {}",
                None,
                AnnotatedLineKind::Added,
                false,
            ),
            LineImportance::Critical
        );
    }

    #[test]
    fn removed_assertion_is_critical() {
        let removed = AnnotatedLineKind::Removed;
        for (path, line) in [
            ("src/lib.rs", "        assert_eq!(total, 3);"),
            ("src/lib.rs", "    debug_assert!(index < len);"),
            ("pkg/sum_test.go", "\tassert.Equal(t, 3, total)"),
            ("pkg/sum_test.go", "\trequire.NoError(t, err)"),
            ("pkg/sum_test.go", "\tt.Fatalf(\"got %d\", total)"),
            ("web/sum.test.ts", "  expect(total).toBe(3);"),
            ("tests/test_sum.py", "    assert total == 3"),
            ("tests/test_sum.py", "    self.assertEqual(total, 3)"),
        ] {
            assert_eq!(
                change_importance(path, line, None, removed, false),
                LineImportance::Critical,
                "{path}: {line}"
            );
        }
    }

    #[test]
    fn assertion_that_is_added_moved_or_rewritten_keeps_its_ordinary_importance() {
        let line = "        assert_eq!(total, 3);";
        assert_eq!(
            change_importance("src/lib.rs", line, None, AnnotatedLineKind::Added, false),
            LineImportance::Medium
        );
        assert_eq!(
            change_importance("src/lib.rs", line, None, AnnotatedLineKind::Removed, true),
            LineImportance::Medium
        );
        assert_eq!(
            change_importance(
                "src/lib.rs",
                line,
                Some("        assert_eq!(total, 4);"),
                AnnotatedLineKind::Removed,
                false
            ),
            LineImportance::Medium
        );
    }

    #[test]
    fn assertion_rewritten_into_a_non_assertion_is_critical() {
        assert_eq!(
            change_importance(
                "src/lib.rs",
                "        assert_eq!(total, 3);",
                Some("        let _ = total;"),
                AnnotatedLineKind::Removed,
                false
            ),
            LineImportance::Critical
        );
    }

    #[test]
    fn test_only_assertion_calls_are_ordinary_outside_test_files() {
        assert_eq!(
            change_importance(
                "web/sum.ts",
                "  expect(total).toBe(3);",
                None,
                AnnotatedLineKind::Removed,
                false
            ),
            LineImportance::Medium
        );
    }

    #[test]
    fn identifiers_that_merely_start_with_assert_are_not_assertions() {
        for line in ["    assertions.push(check);", "    asserted = true;"] {
            assert_eq!(
                change_importance("src/lib.rs", line, None, AnnotatedLineKind::Removed, false),
                LineImportance::Medium,
                "{line}"
            );
        }
    }

    #[test]
    fn public_declarations_are_critical_in_each_language() {
        let added = AnnotatedLineKind::Added;
        for (path, line) in [
            ("src/lib.rs", "    pub fn new() -> Self {"),
            ("src/lib.rs", "pub async fn fetch() {"),
            ("web/api.ts", "export function handler() {"),
            ("pkg/sum.go", "func Sum(values []int) int {"),
            ("pkg/sum.go", "func (s *Server) Serve() error {"),
            ("pkg/sum.go", "type Server struct {"),
            ("app/sum.py", "def total(values):"),
            ("app/sum.py", "class Ledger:"),
            ("App/Sum.swift", "public func total() -> Int {"),
            ("app/Sum.kt", "public fun total(): Int {"),
        ] {
            assert_eq!(
                change_importance(path, line, None, added, false),
                LineImportance::Critical,
                "{path}: {line}"
            );
        }
    }

    #[test]
    fn private_declarations_are_not_critical() {
        let added = AnnotatedLineKind::Added;
        for (path, line) in [
            ("src/lib.rs", "fn helper() {"),
            ("src/lib.rs", "pub(crate) fn helper() {"),
            ("pkg/sum.go", "func sum(values []int) int {"),
            ("pkg/sum.go", "type server struct {"),
            ("app/sum.py", "def _total(values):"),
            ("app/sum.py", "    def total(self):"),
            ("App/Sum.swift", "func total() -> Int {"),
            ("pkg/sum_test.go", "func TestSum(t *testing.T) {"),
            ("tests/test_sum.py", "def test_total():"),
        ] {
            assert_ne!(
                change_importance(path, line, None, added, false),
                LineImportance::Critical,
                "{path}: {line}"
            );
        }
    }

    #[test]
    fn annotate_diff_marks_a_deleted_assertion_critical() {
        let hunks = vec![make_hunk(
            "@@ -1,3 +1,2 @@",
            vec![
                DiffLine::Context("    let total = sum(&values);".into()),
                DiffLine::Removed("    assert_eq!(total, 3);".into()),
                DiffLine::Context("}".into()),
            ],
        )];
        let result = annotate_simple(&hunks);
        let removed = result
            .lines
            .iter()
            .find(|line| line.kind == AnnotatedLineKind::Removed)
            .unwrap();
        assert_eq!(removed.importance, LineImportance::Critical);
    }

    #[test]
    fn low_importance_content_agrees_with_line_classification() {
        for line in ["// note", "use std::fmt;", "#include <stdio.h>", "  "] {
            assert!(is_low_importance_content(line), "{line}");
            assert!(
                classify_importance(line, None, AnnotatedLineKind::Added) <= LineImportance::Low,
                "{line}"
            );
        }
    }

    #[test]
    fn comment_index_preserves_file_level_and_side_filtering() {
        let hunks = vec![DiffHunk {
            header: "@@ -1,2 +1,2 @@".into(),
            lines: vec![
                DiffLine::Context("context".into()),
                DiffLine::Removed("before".into()),
                DiffLine::Added("after".into()),
            ],
        }];
        let thread = |line, original_line, side: &str, is_resolved, is_outdated| CommentThread {
            node_id: "thread".into(),
            path: "sample.rs".into(),
            line,
            original_line,
            side: side.into(),
            comments: Vec::new(),
            is_resolved,
            is_outdated,
        };
        let cases = vec![
            (vec![], false, vec![]),
            (
                vec![thread(None, None, "RIGHT", false, false)],
                false,
                vec![(usize::MAX, vec![0])],
            ),
            (
                vec![thread(Some(1), None, "RIGHT", true, false)],
                true,
                vec![],
            ),
            (
                vec![thread(Some(1), None, "RIGHT", false, true)],
                true,
                vec![],
            ),
            (
                vec![thread(None, Some(1), "RIGHT", false, false)],
                false,
                vec![],
            ),
            (
                vec![thread(None, Some(1), "LEFT", false, false)],
                false,
                vec![(1, vec![0])],
            ),
            (
                vec![thread(Some(2), None, "UNKNOWN", false, false)],
                false,
                vec![(2, vec![0])],
            ),
            (
                vec![
                    thread(Some(1), None, "LEFT", false, false),
                    thread(Some(1), None, "RIGHT", false, false),
                    thread(None, None, "RIGHT", false, false),
                ],
                false,
                vec![(1, vec![0, 1]), (usize::MAX, vec![2])],
            ),
        ];
        for (threads, hide_resolved, expected) in cases {
            assert_eq!(
                build_comment_index_map(
                    &walk_diff(&hunks).collect::<Vec<_>>(),
                    &threads,
                    hide_resolved
                ),
                expected.into_iter().collect()
            );
        }
    }
    #[test]
    fn comment_and_pending_maps_preserve_distinct_context_order_across_hunks() {
        let hunks = vec![
            DiffHunk {
                header: String::new(),
                lines: vec![DiffLine::Context("leading".into())],
            },
            DiffHunk {
                header: "@@ -10,2 +20,2 @@".into(),
                lines: vec![
                    DiffLine::Context("context".into()),
                    DiffLine::Removed("before".into()),
                    DiffLine::Added("after".into()),
                ],
            },
        ];
        let thread = |line, original_line, side: &str| CommentThread {
            node_id: "thread".into(),
            path: "sample.rs".into(),
            line,
            original_line,
            side: side.into(),
            comments: Vec::new(),
            is_resolved: false,
            is_outdated: false,
        };
        let threads = vec![
            thread(Some(10), None, "LEFT"),
            thread(Some(20), None, "RIGHT"),
            thread(None, None, "RIGHT"),
            thread(None, Some(11), "LEFT"),
            thread(Some(21), None, "RIGHT"),
        ];
        let pending = vec![
            ("other.rs", Some(20), "RIGHT"),
            ("sample.rs", Some(20), "RIGHT"),
            ("sample.rs", Some(10), "LEFT"),
            ("sample.rs", None, "RIGHT"),
            ("sample.rs", Some(11), "LEFT"),
            ("sample.rs", Some(21), "RIGHT"),
        ]
        .into_iter()
        .map(|(path, line, side)| PendingReviewComment {
            id: 0,
            path: path.into(),
            line,
            side: side.into(),
            body: "pending".into(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        })
        .collect::<Vec<_>>();
        assert_eq!(
            build_comment_index_map(&walk_diff(&hunks).collect::<Vec<_>>(), &threads, false),
            HashMap::from([
                (2, vec![0, 1]),
                (3, vec![3]),
                (4, vec![4]),
                (usize::MAX, vec![2])
            ])
        );
        assert_eq!(
            build_pending_index_map(
                &walk_diff(&hunks).collect::<Vec<_>>(),
                &pending,
                "sample.rs"
            ),
            HashMap::from([
                (2, vec![1, 2]),
                (3, vec![4]),
                (4, vec![5]),
                (usize::MAX, vec![3])
            ])
        );
    }
    #[test]
    fn ci_lookup_preserves_existing_range_order_and_missing_file_behavior() {
        use crate::pipeline::ci::AnnotationLevel;
        let hunks = vec![DiffHunk {
            header: "@@ -1,8 +1,8 @@".into(),
            lines: (0..8)
                .map(|n| DiffLine::Context(format!("context_{n}")))
                .collect(),
        }];
        let anns = [(1, 5), (2, 2), (3, 7), (6, 6)]
            .into_iter()
            .enumerate()
            .map(|(idx, (start_line, end_line))| CiAnnotation {
                path: "sample.rs".into(),
                start_line,
                end_line,
                level: AnnotationLevel::Warning,
                message: idx.to_string(),
                title: "title".into(),
                check_name: "check".into(),
            })
            .collect::<Vec<_>>();
        let empty = CiAnnotationMap::new();
        let other = CiAnnotationMap::from([("other.rs".into(), anns.clone())]);
        let multiple = CiAnnotationMap::from([
            ("other.rs".into(), anns.clone()),
            ("sample.rs".into(), anns),
        ]);
        for map in [None, Some(&empty), Some(&other), Some(&multiple)] {
            let result = annotate_diff(
                &hunks,
                &MovedCodeMap::empty(),
                0,
                &[],
                &[],
                "sample.rs",
                false,
                map,
            );
            for line in &result.lines {
                if let Some(n) = line.new_line {
                    let expected = map
                        .and_then(|map| map.get("sample.rs"))
                        .map(|anns| crate::pipeline::ci::lookup_ci_annotations(anns, n))
                        .unwrap_or_default();
                    assert_eq!(
                        format!("{:?}", line.ci_annotations),
                        format!("{expected:?}")
                    );
                }
            }
        }
    }

    #[test]
    fn build_aligned_rows_inserts_empty_slots_before_paired_lines() {
        // 1 removed paired with added[2], with 2 newly added lines before it
        let rows = build_aligned_rows(&[Some(2)], 3);
        assert_eq!(
            rows,
            vec![(None, Some(0)), (None, Some(1)), (Some(0), Some(2))]
        );
    }

    #[test]
    fn build_aligned_rows_inserts_empty_slots_before_deleted_lines() {
        // removed[1] paired with added[0], with 1 deleted line before it
        let rows = build_aligned_rows(&[None, Some(0)], 1);
        assert_eq!(rows, vec![(Some(0), None), (Some(1), Some(0))]);
    }

    #[test]
    fn build_aligned_rows_preserves_monotonic_order_for_crossing_pairs() {
        // Crossing pairs (0->2, 1->0, 2->1) must not reorder lines on either side
        let rows = build_aligned_rows(&[Some(2), Some(0), Some(1)], 3);
        let left_seq: Vec<usize> = rows.iter().filter_map(|(l, _)| *l).collect();
        let right_seq: Vec<usize> = rows.iter().filter_map(|(_, r)| *r).collect();
        assert_eq!(left_seq, vec![0, 1, 2]);
        assert_eq!(right_seq, vec![0, 1, 2]);
        // LIS chooses (1->0) and (2->1) so those two pairs align horizontally
        assert!(rows.contains(&(Some(1), Some(0))));
        assert!(rows.contains(&(Some(2), Some(1))));
    }

    #[test]
    fn pair_same_file_moved_edits_populates_paired_content_for_tweaked_line() {
        let patch = "\
@@ -1,12 +1,12 @@
-fn render_card() {
-    let title = \"card\";
-    let padding = 16;
-    let border = 2;
-    draw(title, padding, border);
-}
 fn stay() {
     keep();
 }
+fn render_card() {
+    let title = \"card\";
+    let padding = 24;
+    let border = 2;
+    draw(title, padding, border);
+}";
        let file = crate::types::DiffFile::from_patch("src/renderer.rs", patch, "modified");
        let moved = crate::moved::detect_moved_code(std::slice::from_ref(&file), 2);
        let annotated = annotate_diff(
            &file.hunks,
            &moved,
            0,
            &[],
            &[],
            "src/renderer.rs",
            false,
            None,
        );

        let rem_edit = annotated
            .lines
            .iter()
            .find(|l| l.kind == AnnotatedLineKind::Removed && l.content.contains("padding = 16"))
            .expect("removed edited line");
        let add_edit = annotated
            .lines
            .iter()
            .find(|l| l.kind == AnnotatedLineKind::Added && l.content.contains("padding = 24"))
            .expect("added edited line");
        assert_eq!(
            rem_edit.paired_content.as_deref(),
            Some("    let padding = 24;")
        );
        assert_eq!(
            add_edit.paired_content.as_deref(),
            Some("    let padding = 16;")
        );
    }
}
