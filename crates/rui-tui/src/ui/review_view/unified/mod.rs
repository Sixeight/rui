mod comments;
mod layout;
mod render;

use comments::*;
use layout::*;
use render::*;

use super::{clusters, diff_shared, syntax};

#[cfg(test)]
use crate::types::CommentThreadPresentation as _;
mod app;
pub(super) use app::draw_unified;

use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use syntect::{
    highlighting::Theme,
    parsing::{SyntaxReference, SyntaxSet},
};

use crate::moved::MovedCodeMap;
use crate::pipeline::ci::{AnnotationLevel, CiAnnotationMap};
#[cfg(test)]
use crate::pipeline::density::density_hidden_runs;
use crate::pipeline::density::{
    density_change_summary, density_noise_runs, density_placeholder_label,
    density_signal_peek_for_run,
};
use crate::pipeline::preprocess::preprocess_hunks;
use crate::pipeline::types::{AnnotatedDiff, AnnotatedLineKind};
use crate::types::{
    CommentTarget, CommentThread, DensityMode, DiffFile, DiffFocus, DiffLine, PendingReviewComment,
    format_datetime,
};
use crate::types::{
    ContextExpandDirection, ContextExpandTarget, below_context_window, expanded_context_range,
    expanded_context_window,
};

use super::diff_cursor_maps::{DiffCursorMaps, FoldPreviewTarget, MovedJumpTarget};
use super::helpers::{
    DiffFileTitleMeta, ci_annotation_count_for_file, clip_line_horizontal,
    contains_case_insensitive_lower, cursor_highlight_line, diff_file_title_line, diff_search_line,
    display_file_path, fold_peek_bar_colors, fold_peek_gutter, fold_peek_gutter_style,
    fold_peek_style, fold_placeholder_gutter, fold_placeholder_style, highlight_search_in_line,
    hunk_func_name, hunk_header_line_with_badge_and_gap, hunk_review_hint_label, moved_block_label,
    moved_block_marker, moved_line_no_marker, reaction_summary_spans, selection_highlight_line,
    unresolved_comment_count_for_file, wrap_line,
};
#[cfg(test)]
use super::helpers::{comment_item_count, pending_item_count};
use super::markdown::cached_markdown_to_lines;
use super::panel::ReviewPanel;
use super::syntax::{
    SyntaxContext, append_line_length_marker, bg_added, bg_comment_card, bg_diff_file_header,
    bg_fold, bg_gutter_added, bg_gutter_added_critical, bg_gutter_moved_added,
    bg_gutter_moved_removed, bg_gutter_removed, bg_gutter_removed_critical, bg_hidden_comment,
    bg_hunk_header, bg_moved_added, bg_moved_removed, bg_pending, bg_range_selection, bg_removed,
    brighten_color, cached_highlight, cursor_bg, diff_line_to_line, fg_comment_bar,
    fg_comment_body, fg_comment_border, fg_comment_header, fg_gutter_added,
    fg_gutter_added_critical, fg_gutter_removed, fg_gutter_removed_critical, fg_hidden_comment,
    fg_hunk_func, fg_hunk_sep, fg_line_number, fg_ln_cursor, fg_pending_bar, fg_pending_body,
    fg_pending_border, fg_pending_header, find_syntax, gutter_char_for_importance,
    precompute_file_highlights_with_source, review_border, visualize_whitespace,
};

pub(crate) const NARROW_UNIFIED_DIFF_WIDTH: u16 = 80;

pub(crate) fn unified_is_narrow(panel_width: u16) -> bool {
    panel_width < NARROW_UNIFIED_DIFF_WIDTH
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnifiedColumnLayout {
    pub(crate) ln_w: usize,
    pub(crate) ln_col_width: u16,
    pub(crate) dual_ln: bool,
    pub(crate) comment_wrap_width: usize,
    pub(crate) code_wrap_width: Option<usize>,
}

#[cfg(test)]
pub(crate) fn unified_column_layout(file: &DiffFile, panel_width: u16) -> UnifiedColumnLayout {
    unified_column_layout_with_wrap(file, panel_width, false)
}

pub(crate) fn unified_column_layout_with_wrap(
    file: &DiffFile,
    panel_width: u16,
    force_wrap: bool,
) -> UnifiedColumnLayout {
    let has_old_lines = file.max_old_line > 0;
    let has_new_lines = file.max_new_line > 0;
    let ln_w = file.max_line().max(1).to_string().len();
    let narrow = unified_is_narrow(panel_width);
    let dual_ln = !narrow && has_old_lines && has_new_lines;
    let ln_col_width = if dual_ln {
        (ln_w * 2 + 2) as u16
    } else {
        (ln_w + 1) as u16
    };
    let gutter_width: u16 = 1;
    let comment_wrap_width =
        panel_width.saturating_sub(2 + gutter_width + 1 + ln_col_width) as usize;
    let code_wrap_width = (narrow || force_wrap)
        .then(|| (panel_width.saturating_sub(2 + gutter_width + 1 + ln_col_width) as usize).max(1));
    UnifiedColumnLayout {
        ln_w,
        ln_col_width,
        dual_ln,
        comment_wrap_width,
        code_wrap_width,
    }
}

pub(crate) fn expanded_context_row_count(
    lines: &[String],
    code_wrap_width: Option<usize>,
) -> usize {
    match code_wrap_width {
        Some(width) => lines
            .iter()
            .map(|line| {
                let replaced = crate::types::replace_tabs(line);
                wrapped_code_row_count(&format!(" {replaced}"), width)
            })
            .sum(),
        None => lines.len(),
    }
}

pub(super) fn wrapped_code_row_count(text: &str, max_width: usize) -> usize {
    use unicode_width::UnicodeWidthChar;

    if max_width == 0 || text.is_empty() {
        return 1;
    }
    let mut rows = 1usize;
    let mut col = 0usize;
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if col > 0 && col + cw > max_width {
            rows += 1;
            col = cw;
        } else {
            col += cw;
        }
    }
    rows
}

pub(super) fn wrap_styled_code_line(line: Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    use unicode_width::UnicodeWidthChar;

    if max_width == 0 {
        return vec![line];
    }
    let mut result: Vec<Line<'static>> = Vec::new();
    let mut current_spans: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;

    for span in line.spans {
        let style = span.style;
        let mut buf = String::new();
        for ch in span.content.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if col > 0 && col + cw > max_width {
                if !buf.is_empty() {
                    current_spans.push(Span::styled(std::mem::take(&mut buf), style));
                }
                result.push(Line::from(std::mem::take(&mut current_spans)));
                col = 0;
            }
            buf.push(ch);
            col += cw;
        }
        if !buf.is_empty() {
            current_spans.push(Span::styled(buf, style));
        }
    }
    if !current_spans.is_empty() || result.is_empty() {
        result.push(Line::from(current_spans));
    }
    result
}

fn moved_gutter_char(
    lines: &[crate::pipeline::types::AnnotatedLine],
    line_idx: usize,
    moved_map: &MovedCodeMap,
    file_index: usize,
) -> &'static str {
    let line = &lines[line_idx];
    if !line.is_moved {
        return gutter_char_for_importance(line.importance);
    }

    let current_line_no = line.old_line.or(line.new_line);
    let current_partner = moved_map.partner(file_index, line.diff_idx);
    let is_connected = |other: &crate::pipeline::types::AnnotatedLine, delta: i64| {
        if !other.is_moved || other.kind != line.kind {
            return false;
        }
        let other_line_no = other.old_line.or(other.new_line);
        let other_partner = moved_map.partner(file_index, other.diff_idx);
        match (
            current_line_no,
            other_line_no,
            current_partner,
            other_partner,
        ) {
            (Some(current_no), Some(other_no), Some(current_partner), Some(other_partner)) => {
                other_partner.partner_file_index == current_partner.partner_file_index
                    && other_no as i64 - current_no as i64 == delta
                    && other_partner.partner_line as i64 - current_partner.partner_line as i64
                        == delta
            }
            _ => false,
        }
    };

    let continues_from_prev = line_idx
        .checked_sub(1)
        .and_then(|idx| lines.get(idx))
        .is_some_and(|prev| is_connected(prev, -1));
    let continues_to_next = lines
        .get(line_idx + 1)
        .is_some_and(|next| is_connected(next, 1));

    moved_block_marker(!continues_from_prev, !continues_to_next)
}

fn should_update_sticky_header(header_row: usize, viewport_start: usize) -> bool {
    header_row < viewport_start
}

pub(super) fn remaining_hidden_gap(
    hunks: &[crate::types::DiffHunk],
    expanded: &HashMap<(usize, ContextExpandTarget), Vec<String>>,
    file_index: usize,
    hunk_idx: usize,
) -> Option<usize> {
    let full = expanded_context_range(hunks, hunk_idx)?;
    let above_len = expanded
        .get(&(file_index, ContextExpandTarget::above(hunk_idx)))
        .map_or(0, Vec::len);
    let below_prev_len = if hunk_idx > 0 {
        expanded
            .get(&(file_index, ContextExpandTarget::below(hunk_idx - 1)))
            .map_or(0, Vec::len)
    } else {
        0
    };
    let remaining = full.count.saturating_sub(above_len + below_prev_len);
    (remaining > 0).then_some(remaining)
}

pub(super) fn record_hunk_body_expand_targets(
    map: &mut HashMap<usize, ContextExpandTarget>,
    hunk_idx: usize,
    body_start: usize,
    body_end: usize,
    first_code_row: Option<usize>,
    last_code_row: Option<usize>,
) {
    if body_start >= body_end {
        return;
    }
    let code_start = first_code_row.unwrap_or(body_start);
    let code_end = last_code_row.unwrap_or(body_end - 1);
    for row in body_start..body_end {
        let direction = if row > code_end
            || (row > code_start && code_end.saturating_sub(row) < row - code_start)
        {
            ContextExpandDirection::Below
        } else {
            ContextExpandDirection::Above
        };
        map.insert(
            row,
            ContextExpandTarget {
                hunk_idx,
                direction,
            },
        );
    }
}

pub(super) fn adaptive_hidden_runs_for_rendering(
    annotated: &crate::pipeline::types::AnnotatedDiff,
    expanded: &HashMap<(usize, ContextExpandTarget), Vec<String>>,
    adaptive_fold_expanded: &HashSet<(usize, usize)>,
    file_index: usize,
) -> (HashMap<usize, usize>, HashMap<usize, usize>) {
    let mut hidden_runs = HashMap::new();
    let mut expanded_line_to_start = HashMap::new();
    let mut line_idx = 0;
    let mut current_hunk: Option<usize> = None;
    let mut saw_non_header_in_hunk = false;

    while line_idx < annotated.lines.len() {
        let line = &annotated.lines[line_idx];
        if line.kind == AnnotatedLineKind::HunkHeader {
            current_hunk = Some(current_hunk.map_or(0, |h| h + 1));
            saw_non_header_in_hunk = false;
            line_idx += 1;
            continue;
        }

        if line.is_adaptive_hidden {
            let start = line_idx;
            let is_leading = !saw_non_header_in_hunk;
            while line_idx < annotated.lines.len() && annotated.lines[line_idx].is_adaptive_hidden {
                line_idx += 1;
            }
            let end = line_idx;
            saw_non_header_in_hunk = true;
            let is_trailing = end == annotated.lines.len()
                || annotated.lines[end].kind == AnnotatedLineKind::HunkHeader;

            if adaptive_fold_expanded.contains(&(file_index, start)) {
                for idx in start..end {
                    expanded_line_to_start.insert(idx, start);
                }
                continue;
            }

            let revealed_by_context = current_hunk.is_some_and(|hunk_idx| {
                (is_leading
                    && expanded.contains_key(&(file_index, ContextExpandTarget::above(hunk_idx))))
                    || (is_trailing
                        && (expanded
                            .contains_key(&(file_index, ContextExpandTarget::below(hunk_idx)))
                            || expanded.contains_key(&(
                                file_index,
                                ContextExpandTarget::above(hunk_idx + 1),
                            ))))
            });

            if !revealed_by_context {
                hidden_runs.insert(start, end - start);
            }
            continue;
        }

        saw_non_header_in_hunk = true;
        line_idx += 1;
    }

    (hidden_runs, expanded_line_to_start)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn count_annotated_unified_items(
    annotated: &crate::pipeline::types::AnnotatedDiff,
    moved_map: &MovedCodeMap,
    threads: &[CommentThread],
    pending: &[PendingReviewComment],
    truncated: bool,
    lock_summary_lines: usize,
    wrap_width: usize,
    file_index: usize,
    indent_fold_expanded: &std::collections::HashSet<(usize, usize)>,
    expanded: &HashMap<(usize, ContextExpandTarget), Vec<String>>,
    density_mode: DensityMode,
    density_fold_expanded: &std::collections::HashSet<(usize, usize)>,
    cluster_count: usize,
) -> usize {
    let mut total = annotated.lines.len() + lock_summary_lines;
    total += annotated
        .lines
        .iter()
        .filter(|line| moved_map.block(file_index, line.diff_idx).is_some())
        .count();

    // Indent-only fold: subtract folded lines (block_count - 1 per folded block)
    for block in &annotated.paired_blocks {
        let block_end = block.start + block.removed_count + block.added_count;
        let all_indent = (block.start..block_end).all(|i| annotated.lines[i].is_indent_only);
        if all_indent
            && block.removed_count + block.added_count > 0
            && !indent_fold_expanded.contains(&(file_index, block.start))
        {
            let block_size = block.removed_count + block.added_count;
            total -= block_size - 1; // keep 1 for the placeholder
        }
    }

    // Hunk separators: one separator before each HunkHeader except the first
    let hunk_count = annotated
        .lines
        .iter()
        .filter(|l| l.kind == crate::pipeline::types::AnnotatedLineKind::HunkHeader)
        .count();
    if hunk_count > 1 {
        total += hunk_count - 1;
    }

    // Logical-change cluster headers
    total += cluster_count;

    // Substitution summary lines: one per detected substitution
    total += annotated.substitutions.len();

    // Adaptive hidden: count hidden runs → each run becomes 1 placeholder instead of N lines
    let empty_adaptive = HashSet::new();
    for &run_len in
        adaptive_hidden_runs_for_rendering(annotated, expanded, &empty_adaptive, file_index)
            .0
            .values()
    {
        total -= run_len;
        total += 1; // placeholder
    }

    // Density folds: each run becomes 1 placeholder instead of N lines
    for &run_len in
        density_hidden_runs(annotated, density_mode, file_index, density_fold_expanded).values()
    {
        total -= run_len;
        total += 1;
    }

    for aline in &annotated.lines {
        total += ci_annotation_item_count(&aline.ci_annotations);
    }
    for thread_indices in annotated.comment_map.values() {
        for &ti in thread_indices {
            total += comment_item_count(&threads[ti], wrap_width);
        }
    }
    for pending_indices in annotated.pending_map.values() {
        for &pi in pending_indices {
            total += pending_item_count(&pending[pi], wrap_width);
        }
    }
    if truncated {
        total += 1;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual whitespace filtering timing"]
    fn benchmark_whitespace_filter_per_redraw() {
        use std::hint::black_box;
        use std::time::Instant;

        let hunks: Vec<_> = (0..1_000)
            .map(|index| crate::types::DiffHunk {
                header: format!("@@ -{},10 +{},10 @@", index * 20 + 1, index * 20 + 1),
                lines: (0..10)
                    .flat_map(|_| {
                        [
                            DiffLine::Removed("    let value = before();".into()),
                            DiffLine::Added("    let value = after();".into()),
                        ]
                    })
                    .collect(),
            })
            .collect();
        let mut samples = Vec::new();
        for _ in 0..9 {
            let started = Instant::now();
            for _ in 0..30 {
                black_box(preprocess_hunks(black_box(&hunks), true));
            }
            samples.push(started.elapsed().as_secs_f64() / 30.0);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "1k hunks / 20k lines: {:.3} ms/filter",
            samples[4] * 1_000.0
        );
    }

    #[test]
    fn sticky_header_only_tracks_headers_before_the_viewport() {
        assert!(should_update_sticky_header(9, 10));
        assert!(!should_update_sticky_header(10, 10));
        assert!(!should_update_sticky_header(20, 10));
    }
    use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance};
    use std::collections::{HashMap, HashSet};

    fn make_line(kind: AnnotatedLineKind) -> AnnotatedLine {
        AnnotatedLine {
            diff_idx: 0,
            old_line: None,
            new_line: None,
            kind,
            content: String::new(),
            paired_content: None,
            is_moved: false,
            ci_annotations: vec![],
            importance: LineImportance::High,
            is_indent_only: false,
            is_adaptive_hidden: false,
            is_reformat_significant: false,
            is_substitution: false,
        }
    }

    #[test]
    fn adaptive_hidden_runs_for_rendering_skips_expanded_hunk_placeholder() {
        let mut hidden = make_line(AnnotatedLineKind::Context);
        hidden.is_adaptive_hidden = true;

        let annotated = AnnotatedDiff {
            lines: vec![
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Context),
                hidden.clone(),
                hidden,
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Added),
            ],
            paired_blocks: vec![],
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: vec![],
        };

        let (runs, _) = adaptive_hidden_runs_for_rendering(
            &annotated,
            &HashMap::from([(
                (0, ContextExpandTarget::above(1)),
                vec!["line2".to_string(), "line3".to_string()],
            )]),
            &HashSet::new(),
            0,
        );

        assert!(runs.is_empty());
    }

    #[test]
    fn count_annotated_unified_items_excludes_expanded_hunk_placeholder() {
        let mut hidden = make_line(AnnotatedLineKind::Context);
        hidden.is_adaptive_hidden = true;

        let annotated = AnnotatedDiff {
            lines: vec![
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Context),
                hidden.clone(),
                hidden,
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Added),
            ],
            paired_blocks: vec![],
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: vec![],
        };

        let total = count_annotated_unified_items(
            &annotated,
            &MovedCodeMap::empty(),
            &[],
            &[],
            false,
            0,
            80,
            0,
            &HashSet::new(),
            &HashMap::from([(
                (0, ContextExpandTarget::above(1)),
                vec!["line2".to_string(), "line3".to_string()],
            )]),
            DensityMode::Normal,
            &HashSet::new(),
            0,
        );

        assert_eq!(total, 7);
    }

    #[test]
    fn count_annotated_unified_items_includes_cluster_headers() {
        let annotated = AnnotatedDiff {
            lines: vec![
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Added),
                make_line(AnnotatedLineKind::HunkHeader),
                make_line(AnnotatedLineKind::Added),
            ],
            paired_blocks: vec![],
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: vec![],
        };

        let total = count_annotated_unified_items(
            &annotated,
            &MovedCodeMap::empty(),
            &[],
            &[],
            false,
            0,
            80,
            0,
            &HashSet::new(),
            &HashMap::new(),
            DensityMode::Normal,
            &HashSet::new(),
            1,
        );

        // 4 lines + 1 hunk separator + 1 cluster header
        assert_eq!(total, 6);
    }

    #[test]
    fn comment_reaction_targets_switch_to_reply_comment() {
        let thread = CommentThread {
            node_id: "thread".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(10),
            original_line: None,
            side: "RIGHT".to_string(),
            comments: vec![
                crate::types::ReviewComment {
                    is_minimized: false,
                    id: 1,
                    node_id: "comment-1".to_string(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".to_string(),
                    body: "parent".to_string(),
                    created_at: "2026-03-11T10:00:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/lib.rs".to_string(),
                    line: Some(10),
                    original_line: None,
                    side: "RIGHT".to_string(),
                    reactions: HashMap::new(),
                },
                crate::types::ReviewComment {
                    is_minimized: false,
                    id: 2,
                    node_id: "comment-2".to_string(),
                    html_url: String::new(),
                    review_id: None,
                    author: "bob".to_string(),
                    body: "reply".to_string(),
                    created_at: "2026-03-11T10:01:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/lib.rs".to_string(),
                    line: Some(10),
                    original_line: None,
                    side: "RIGHT".to_string(),
                    reactions: HashMap::new(),
                },
            ],
            is_resolved: false,
            is_outdated: false,
        };

        let targets = comment_reaction_targets(&thread, 0, None, 80);

        assert_eq!(targets.len(), thread.display_lines() + 2);
        assert_eq!(
            targets[0],
            Some(crate::types::ReactionTarget::ReviewComment(1))
        );
        assert_eq!(
            targets[1],
            Some(crate::types::ReactionTarget::ReviewComment(1))
        );
        assert_eq!(
            targets[2],
            Some(crate::types::ReactionTarget::ReviewComment(1))
        );
        assert_eq!(
            targets[3],
            Some(crate::types::ReactionTarget::ReviewComment(2))
        );
        assert_eq!(
            targets[4],
            Some(crate::types::ReactionTarget::ReviewComment(2))
        );
        assert_eq!(
            targets[5],
            Some(crate::types::ReactionTarget::ReviewComment(2))
        );
        assert_eq!(
            targets[6],
            Some(crate::types::ReactionTarget::ReviewComment(1))
        );
    }

    #[test]
    fn comment_reply_targets_switch_to_reply_comment() {
        let thread = CommentThread {
            node_id: "thread".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(10),
            original_line: None,
            side: "RIGHT".to_string(),
            comments: vec![
                crate::types::ReviewComment {
                    is_minimized: false,
                    id: 1,
                    node_id: "comment-1".to_string(),
                    html_url: String::new(),
                    review_id: None,
                    author: "alice".to_string(),
                    body: "parent".to_string(),
                    created_at: "2026-03-11T10:00:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/lib.rs".to_string(),
                    line: Some(10),
                    original_line: None,
                    side: "RIGHT".to_string(),
                    reactions: HashMap::new(),
                },
                crate::types::ReviewComment {
                    is_minimized: false,
                    id: 2,
                    node_id: "comment-2".to_string(),
                    html_url: String::new(),
                    review_id: None,
                    author: "bob".to_string(),
                    body: "reply".to_string(),
                    created_at: "2026-03-11T10:01:00Z".to_string(),
                    updated_at: String::new(),
                    path: "src/lib.rs".to_string(),
                    line: Some(10),
                    original_line: None,
                    side: "RIGHT".to_string(),
                    reactions: HashMap::new(),
                },
            ],
            is_resolved: false,
            is_outdated: false,
        };

        let targets = comment_reply_targets(&thread, 0, None, 80);

        assert_eq!(targets.len(), thread.display_lines() + 2);
        assert_eq!(targets[0], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[1], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[2], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[3], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[4], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[5], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[6], CommentTarget::Reply { comment_id: 1 });
    }

    #[test]
    fn draw_unified_renders_file_header_while_annotation_is_computing() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut file = DiffFile::from_status("src/lib.rs", "modified");
        file.added = 3;
        file.removed = 1;
        app.set_diff_files_for_test(vec![file]);
        app.request_bg_annotation(0);
        assert!(app.is_annotation_computing(0));

        let backend = TestBackend::new(60, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.contains("src/lib.rs"),
            "expected file header to stay visible while annotation computes, got: {rendered:?}"
        );
    }

    #[test]
    fn unified_layout_cache_reuses_rows_and_cursor_maps_across_redraws() {
        use ratatui::{Terminal, backend::TestBackend};

        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = "@@ -1,10 +1,12 @@ fn alpha()\n ctx1\n+add1\n ctx2\n ctx3\n ctx4\n ctx5\n ctx6\n ctx7\n ctx8\n ctx9\n+add2\n";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);

        let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let first_rows = UNIFIED_LAYOUT_CACHE
            .with(|cell| Arc::clone(&cell.borrow().as_ref().expect("layout cached").layout.rows));
        let first_comments = app.diff_cursor_maps().comments;

        // Scroll down and redraw: cached layout & cursor maps must be reused without rebuilding.
        app.set_diff_scroll_for_test(4);
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let second_rows = UNIFIED_LAYOUT_CACHE
            .with(|cell| Arc::clone(&cell.borrow().as_ref().expect("layout cached").layout.rows));
        let second_comments = app.diff_cursor_maps().comments;
        assert!(Arc::ptr_eq(&first_rows, &second_rows));
        assert!(Arc::ptr_eq(&first_comments, &second_comments));

        // Sticky hunk header should appear at top of code area once scrolled past hunk header.
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.contains("fn alpha()"),
            "expected sticky hunk header after scrolling, got: {rendered:?}"
        );

        // Changing width invalidates cached layout.
        let mut narrow = Terminal::new(TestBackend::new(50, 8)).unwrap();
        narrow
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let third_rows = UNIFIED_LAYOUT_CACHE
            .with(|cell| Arc::clone(&cell.borrow().as_ref().expect("layout cached").layout.rows));
        assert!(!Arc::ptr_eq(&second_rows, &third_rows));
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn narrow_unified_diff_uses_single_line_number_column_and_wraps_long_code_lines() {
        use ratatui::{Terminal, backend::TestBackend};

        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
        let patch = "@@ -10,2 +20,2 @@\n context_line\n-let old_value = \"abcdefghijklmnopqrstuvwxyz0123456789_OLDEND\";\n+let new_value = \"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_NEWEND\";";
        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/mobile.rs",
            patch,
            "modified",
        )]);

        let render_rows = |width: u16, height: u16| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw_unified(frame, &app, frame.area()))
                .unwrap();
            (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| terminal.backend().buffer().cell((x, y)).unwrap().symbol())
                        .collect()
                })
                .collect()
        };

        let narrow_rows = render_rows(46, 16);
        assert!(
            narrow_rows.iter().any(|row| row.contains("_OLDEND")),
            "expected wrapped removed line tail to stay visible: {narrow_rows:?}"
        );
        assert!(
            narrow_rows.iter().any(|row| row.contains("_NEWEND")),
            "expected wrapped added line tail to stay visible: {narrow_rows:?}"
        );
        let context_row = narrow_rows
            .iter()
            .find(|row| row.contains("context_line"))
            .expect("context line should render");
        assert!(
            context_row.contains("20 ") && !context_row.contains("10 20"),
            "expected compact single line-number column on narrow terminal, got: {context_row:?}"
        );
        assert!(
            narrow_rows
                .iter()
                .any(|row| row.contains("11 ") && row.contains("let old_value")),
            "expected removed line to show old line number: {narrow_rows:?}"
        );
        assert!(
            narrow_rows
                .iter()
                .any(|row| row.contains("21 ") && row.contains("let new_value")),
            "expected added line to show new line number: {narrow_rows:?}"
        );

        // Wrapped continuation rows keep the same comment target as the first visual row.
        let comments = app.diff_cursor_maps().comments;
        let added_targets: Vec<_> = comments
            .iter()
            .filter(|target| {
                matches!(
                    target,
                    CommentTarget::Line {
                        line: 21,
                        side,
                        ..
                    } if side == "RIGHT"
                )
            })
            .collect();
        assert!(
            added_targets.len() >= 2,
            "expected wrapped added line to occupy multiple cursor rows sharing line 21 target: {comments:?}"
        );

        // Wide terminals keep dual line numbers and single-row (unwrapped) code lines.
        let wide_rows = render_rows(100, 16);
        let wide_context = wide_rows
            .iter()
            .find(|row| row.contains("context_line"))
            .expect("context line should render on wide terminal");
        assert!(
            wide_context.contains("10 20"),
            "expected dual line numbers on wide terminal, got: {wide_context:?}"
        );
        let wide_added_targets = app
            .diff_cursor_maps()
            .comments
            .iter()
            .filter(|target| {
                matches!(
                    target,
                    CommentTarget::Line {
                        line: 21,
                        side,
                        ..
                    } if side == "RIGHT"
                )
            })
            .count();
        assert_eq!(wide_added_targets, 1);
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn wrap_styled_code_line_preserves_spans_and_matches_row_count() {
        let style_a = Style::default().fg(Color::Green);
        let style_b = Style::default().fg(Color::Yellow);
        let line = Line::from(vec![
            Span::styled("    fn ", style_a),
            Span::styled("日本語テスト_abcdef", style_b),
        ]);
        let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();

        for width in [1, 4, 8, 12, 40] {
            let wrapped = wrap_styled_code_line(line.clone(), width);
            assert_eq!(
                wrapped.len(),
                wrapped_code_row_count(&plain, width),
                "row count mismatch at width {width}"
            );
            let rejoined: String = wrapped
                .iter()
                .flat_map(|row| row.spans.iter().map(|span| span.content.as_ref()))
                .collect();
            assert_eq!(rejoined, plain, "text corrupted at width {width}");
        }

        assert_eq!(wrapped_code_row_count("", 10), 1);
        assert_eq!(wrap_styled_code_line(Line::default(), 10).len(), 1);
    }

    #[test]
    fn unified_expanded_context_replaces_tabs_before_rendering() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/driver.go",
            "@@ -1,1 +1,1 @@\n package driver\n@@ -4,1 +4,1 @@\n func tail() {}",
            "modified",
        )]);
        app.set_expanded_range_for_test(0, 1, vec!["\t\treturn nil, err".to_string()]);

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();

        let buf = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let sym = buf[(x, y)].symbol();
                assert!(
                    !sym.contains('\t'),
                    "rendered cell ({x}, {y}) must not contain raw tab: {sym:?}"
                );
                rendered.push_str(sym);
            }
            rendered.push('\n');
        }
        assert!(
            rendered.contains("        return nil, err"),
            "expected expanded context tabs to render as 4 spaces each:\n{rendered}"
        );
        // Expanded context should be syntax-highlighted (e.g. Go keyword `return` differs from `err`).
        let exp_row = (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .contains("return nil, err")
            })
            .expect("expanded row should render");
        let row_fgs: std::collections::HashSet<_> = (0..buf.area.width)
            .filter_map(|x| {
                let cell = &buf[(x, exp_row)];
                (!cell.symbol().trim().is_empty()).then_some(cell.fg)
            })
            .collect();
        assert!(
            row_fgs.len() >= 2,
            "expected syntax highlighting colors on expanded context row, got: {row_fgs:?}"
        );
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_wide_panel_shows_clip_marker_when_not_wrapped_and_wraps_when_forced() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let long_line = "x".repeat(120);
        let patch = format!("@@ -1,1 +1,1 @@\n+{long_line}");
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/long.rs", &patch, "added")]);

        let mut terminal = Terminal::new(TestBackend::new(90, 8)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains('▸'),
            "expected inline right-clip marker on clipped line:\n{rendered}"
        );
        assert!(
            rendered.contains('▶'),
            "expected bottom-border right-overflow indicator:\n{rendered}"
        );

        let file = &app.diff_files()[0];
        let unwrapped = unified_column_layout_with_wrap(file, 90, false);
        let wrapped = unified_column_layout_with_wrap(file, 90, true);
        assert_eq!(unwrapped.code_wrap_width, None);
        assert!(wrapped.code_wrap_width.is_some());
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_sticky_header_stays_visible_when_next_hunk_appears_below() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let patch = "\
@@ -1,4 +1,4 @@ fn first_scope()
 line1
-old1
+new1
 line2
@@ -40,2 +40,2 @@ fn second_scope()
-old2
+new2";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        // Scroll past first hunk header (row 0) while second hunk header is visible below.
        app.set_diff_scroll_for_test(1);
        app.set_diff_cursor_for_test(2);

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("↳ fn first_scope()"),
            "expected sticky header for first_scope even when second_scope is visible below:\n{rendered}"
        );
        assert!(
            rendered.contains("⋯ 36 lines"),
            "expected hidden gap count on second hunk header:\n{rendered}"
        );
        assert!(
            rendered.contains("▎-"),
            "expected explicit '-' marker in unified gutter for removed lines:\n{rendered}"
        );
        assert!(
            rendered.contains("▎+"),
            "expected explicit '+' marker in unified gutter for added lines:\n{rendered}"
        );
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    #[ignore = "manual unified draw timing"]
    fn benchmark_unified_draw_per_redraw() {
        use ratatui::{Terminal, backend::TestBackend};
        use std::hint::black_box;
        use std::time::Instant;

        let hunks: Vec<_> = (0..1_000)
            .map(|index| crate::types::DiffHunk {
                header: format!(
                    "@@ -{},10 +{},10 @@ fn item_{index}()",
                    index * 20 + 1,
                    index * 20 + 1
                ),
                lines: (0..10)
                    .flat_map(|_| {
                        [
                            DiffLine::Removed("    let value = before();".into()),
                            DiffLine::Added("    let value = after();".into()),
                        ]
                    })
                    .collect(),
            })
            .collect();
        let mut file = DiffFile::from_status("src/large.rs", "modified");
        file.hunks = hunks;
        file.added = 10_000;
        file.removed = 10_000;
        file.max_old_line = 20_000;
        file.max_new_line = 20_000;

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_diff_files_for_test(vec![file]);

        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        // Warm annotation + layout cache
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();

        let mut samples = Vec::new();
        for _ in 0..9 {
            let started = Instant::now();
            for step in 0..30 {
                app.set_diff_scroll_for_test(step * 10);
                terminal
                    .draw(|frame| draw_unified(frame, black_box(&app), frame.area()))
                    .unwrap();
            }
            samples.push(started.elapsed().as_secs_f64() / 30.0);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "20k lines unified draw (cached): {:.3} ms/frame",
            samples[4] * 1_000.0
        );
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_ci_annotation_and_pending_comment_icons_adapt_to_nerd_mode() {
        use crate::pipeline::ci::{AnnotationLevel, CiAnnotation};
        use crate::types::PendingReviewComment;
        use ratatui::{Terminal, backend::TestBackend, widgets::List};

        let render_items = |items: Vec<ListItem<'static>>| {
            let height = items.len().max(1) as u16;
            let mut term = Terminal::new(TestBackend::new(60, height)).unwrap();
            term.draw(|frame| frame.render_widget(List::new(items), frame.area()))
                .unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        let notice = CiAnnotation {
            path: "src/lib.rs".into(),
            start_line: 10,
            end_line: 10,
            level: AnnotationLevel::Notice,
            message: "hint".into(),
            title: "clippy".into(),
            check_name: "lint".into(),
        };
        let warning = CiAnnotation {
            level: AnnotationLevel::Warning,
            ..notice.clone()
        };
        let failure = CiAnnotation {
            level: AnnotationLevel::Failure,
            ..notice.clone()
        };
        let pending = PendingReviewComment {
            id: 1,
            path: "src/lib.rs".into(),
            line: Some(10),
            start_line: None,
            side: "RIGHT".into(),
            start_side: None,
            in_reply_to: None,
            body: "nit".into(),
        };

        let unicode_ann = render_items(vec![
            ci_annotation_item(&failure),
            ci_annotation_item(&warning),
            ci_annotation_item(&notice),
        ]);
        assert!(unicode_ann.contains("✗ [lint]"), "{unicode_ann}");
        assert!(unicode_ann.contains("⚠ [lint]"), "{unicode_ann}");
        assert!(unicode_ann.contains("ℹ [lint]"), "{unicode_ann}");

        let unicode_pending = render_items(pending_comment_items(&pending, 0, None, 50));
        assert!(
            unicode_pending.contains("✏ You (pending)"),
            "{unicode_pending}"
        );

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            let nerd_ann = render_items(vec![
                ci_annotation_item(&failure),
                ci_annotation_item(&warning),
                ci_annotation_item(&notice),
            ]);
            assert!(nerd_ann.contains("\u{ea76} [lint]"), "{nerd_ann}");
            assert!(nerd_ann.contains("\u{ea6c} [lint]"), "{nerd_ann}");
            assert!(nerd_ann.contains("\u{ea74} [lint]"), "{nerd_ann}");

            let nerd_pending = render_items(pending_comment_items(&pending, 0, None, 50));
            assert!(
                nerd_pending.contains("\u{ea73} You (pending)"),
                "{nerd_pending}"
            );
        });
    }

    #[test]
    fn unified_comment_wrap_width_accounts_for_gutter_gap() {
        let file = DiffFile::from_patch("src/lib.rs", "@@ -1,2 +1,2 @@\n a\n+b", "modified");
        let wide = unified_column_layout_with_wrap(&file, 100, true);
        assert_eq!(Some(wide.comment_wrap_width), wide.code_wrap_width);
        let narrow = unified_column_layout_with_wrap(&file, 60, false);
        assert_eq!(Some(narrow.comment_wrap_width), narrow.code_wrap_width);
    }

    #[test]
    fn unified_range_selection_and_cursor_fill_full_row_and_gutter() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,3 +1,3 @@\n short\n \n+added",
            "modified",
        )]);
        // Cursor on context row 1 ("short") without selection -> gutter cols also get cursor_bg.
        app.set_diff_cursor_for_test(1);
        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        // y=0 border, y=1 file header, y=2 row0 (hunk), y=3 row1 ("short"), y=4 row2 (blank)
        assert_eq!(
            buf.cell((1, 3)).unwrap().bg,
            cursor_bg(),
            "cursor row gutter bar should have cursor_bg"
        );
        assert_eq!(
            buf.cell((2, 3)).unwrap().bg,
            cursor_bg(),
            "cursor row gutter gap should have cursor_bg"
        );

        // Start visual range selection across rows 1..=2 (short line + blank line).
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.set_diff_cursor_for_test(2);
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        // Rightmost inner cell (x=58) on both short line (y=3) and blank line (y=4) must have selection bg.
        assert_eq!(buf.cell((58, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((58, 4)).unwrap().bg, bg_range_selection());
        // Gutter columns on selected rows must also carry selection bg.
        assert_eq!(buf.cell((1, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((2, 4)).unwrap().bg, bg_range_selection());
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_fold_rows_fill_full_width_and_cursor_overrides_adaptive_fold() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        let mut patch = String::from("@@ -1,14 +1,14 @@\n-old_a\n+new_a\n");
        for i in 1..=10 {
            patch.push_str(&format!(" ctx_{i}\n"));
        }
        patch.push_str("-old_b\n+new_b\n");
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", &patch, "modified")]);

        let mut terminal = Terminal::new(TestBackend::new(80, 14)).unwrap();
        app.set_diff_cursor_for_test(0);
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let fold_y = (0..14)
            .find(|&y| {
                (0..80)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .contains("⋯")
            })
            .expect("adaptive fold row should render");
        // Non-cursor fold row should carry bg_fold all the way to the right edge.
        assert_eq!(buf.cell((78, fold_y)).unwrap().bg, bg_fold());

        // Move cursor onto the adaptive fold row: both text and trailing cells should use cursor_bg.
        let fold_row_idx = (fold_y - 2) as usize;
        app.set_diff_cursor_for_test(fold_row_idx);
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let text_x = (0..80)
            .find(|&x| buf.cell((x, fold_y)).unwrap().symbol() == "⋯")
            .unwrap();
        assert_eq!(buf.cell((text_x, fold_y)).unwrap().bg, cursor_bg());
        assert_eq!(buf.cell((78, fold_y)).unwrap().bg, cursor_bg());
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_expanded_context_wraps_when_code_wrapping_is_active() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n head\n@@ -5,1 +5,1 @@\n tail",
            "modified",
        )]);
        app.set_expanded_range_for_test(
            0,
            1,
            vec!["let long_expanded_line_prefix = compute_expanded_tail_marker();".to_string()],
        );

        // Width 45 (< NARROW_UNIFIED_DIFF_WIDTH) enables code wrapping.
        let mut terminal = Terminal::new(TestBackend::new(45, 12)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..12)
            .map(|y| {
                (0..45)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("tail_marker"),
            "wrapped expanded context should preserve tail text:\n{rendered}"
        );
        assert!(
            rendered.contains('↪'),
            "wrapped expanded context continuation row should show wrap arrow:\n{rendered}"
        );
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_sticky_header_covers_gutter_and_line_number_columns() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let patch = "@@ -1,3 +1,3 @@ fn scope_name()\n-old1\n+new1\n line2\n line3\n line4\n line5\n line6\n line7";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        app.set_diff_scroll_for_test(1);
        app.set_diff_cursor_for_test(2);

        let mut terminal = Terminal::new(TestBackend::new(80, 7)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        // Top content row is y=2 (border y=0, file header y=1).
        let sticky_bg = crate::ui::theme::surface_sticky();
        assert_eq!(
            buf.cell((1, 2)).unwrap().bg,
            sticky_bg,
            "sticky header should cover gutter column instead of leaving stale diff gutter"
        );
        assert_eq!(
            buf.cell((4, 2)).unwrap().bg,
            sticky_bg,
            "sticky header should cover line number column"
        );
        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_zx_expands_targeted_position_above_or_below_hunk() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            (1..=80)
                .map(|line| format!("line_{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_worktree_path_for_test(dir.path().to_path_buf());
        let patch = "\
@@ -20,4 +20,4 @@ fn first()
 line_20
-old_21
+line_21
 line_22
 line_23
@@ -60,4 +60,4 @@ fn second()
 line_60
-old_61
+line_61
 line_62
 line_63";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let mut terminal = Terminal::new(TestBackend::new(90, 30)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();

        // Rows:
        // 0: HunkHeader 0, 1..=5: hunk 0 body (line_20, -old_21, +line_21, line_22, line_23),
        // 6: HunkSep, 7: HunkHeader 1, 8..=12: hunk 1 body.
        assert_eq!(
            app.context_expand_target_at_cursor(),
            Some(ContextExpandTarget::above(0))
        );

        // Move to bottom line of hunk 0 (row 5: line_23) and press zx -> expands below hunk 0.
        app.set_diff_cursor_for_test(5);
        assert_eq!(
            app.context_expand_target_at_cursor(),
            Some(ContextExpandTarget::below(0))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(
            !app.expanded_ranges()
                .contains_key(&(0, ContextExpandTarget::above(0)))
        );
        let below_0 = app
            .expanded_ranges()
            .get(&(0, ContextExpandTarget::below(0)))
            .expect("bottom of hunk 0 should expand below hunk 0");
        assert_eq!(below_0.first().map(String::as_str), Some("line_24"));
        assert_eq!(below_0.last().map(String::as_str), Some("line_33"));

        // Redraw and confirm expanded lines render below hunk 0 and gap count on hunk 1 shrunk from 36 to 26.
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let pos_line_23 = rendered.find("line_23").expect("line_23 should render");
        let pos_line_24 = rendered.find("line_24").expect("line_24 should render");
        let pos_second = rendered
            .find("fn second()")
            .expect("hunk 1 header should render");
        assert!(pos_line_23 < pos_line_24 && pos_line_24 < pos_second);
        assert!(
            rendered.contains("⋯ 26 lines"),
            "expected hunk 1 hidden gap to shrink from 36 to 26:\n{rendered}"
        );

        // Move to bottom line of last hunk (hunk 1) and press zx -> expands tail (64..=73) without expanding above hunk 1.
        app.set_diff_cursor_for_test(22);
        assert_eq!(
            app.context_expand_target_at_cursor(),
            Some(ContextExpandTarget::below(1))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(
            !app.expanded_ranges()
                .contains_key(&(0, ContextExpandTarget::above(1)))
        );
        let below_1 = app
            .expanded_ranges()
            .get(&(0, ContextExpandTarget::below(1)))
            .expect("bottom of last hunk should expand tail");
        assert_eq!(below_1.first().map(String::as_str), Some("line_64"));
        assert_eq!(below_1.last().map(String::as_str), Some("line_73"));

        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn unified_zx_expands_bottom_adaptive_fold_without_expanding_above_hunk() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::{Terminal, backend::TestBackend};

        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            (1..=40)
                .map(|line| format!("line_{line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: dir.path().to_path_buf(),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        app.set_worktree_path_for_test(dir.path().to_path_buf());
        // Single-line edit with 3 context lines above and below -> outer context lines are adaptive-hidden.
        let patch = "\
@@ -20,7 +20,7 @@ fn small_edit()
 line_20
 line_21
 line_22
-old_23
+line_23
 line_24
 line_25
 line_26";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        app.set_review_screen_for_test(DiffFocus::DiffContent);

        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();

        // Rows: 0=HunkHeader, 1=AdaptiveFold(line_20), 2=line_21, 3=line_22, 4=-old_23, 5=+line_23, 6=line_24, 7=line_25, 8=AdaptiveFold(line_26).
        app.set_diff_cursor_for_test(8);
        assert!(
            app.adaptive_fold_at_cursor().is_some(),
            "bottom adaptive fold should be addressable at cursor"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));

        assert!(
            app.expanded_ranges().is_empty(),
            "expanding adaptive fold should not expand above the hunk"
        );
        assert_eq!(app.adaptive_fold_expanded().len(), 1);

        terminal
            .draw(|frame| draw_unified(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let rendered: String = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("line_26"),
            "bottom adaptive fold line should now be visible:\n{rendered}"
        );
        assert!(
            !rendered.contains("line_20"),
            "top adaptive fold should remain collapsed:\n{rendered}"
        );

        UNIFIED_LAYOUT_CACHE.with(|cell| *cell.borrow_mut() = None);
    }
}
