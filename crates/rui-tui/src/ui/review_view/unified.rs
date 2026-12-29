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

/// Count how many display lines a set of CI annotations will occupy.
/// Each annotation takes 1 line.
#[cfg(test)]
fn ci_annotation_item_count(annotations: &[crate::pipeline::ci::CiAnnotation]) -> usize {
    annotations.len()
}

/// Render a single CI annotation item as a ListItem.
fn ci_annotation_item(ann: &crate::pipeline::ci::CiAnnotation) -> ListItem<'static> {
    let prefix = crate::ui::icons::ci_annotation_symbol(&ann.level);
    let color = match ann.level {
        AnnotationLevel::Failure => crate::ui::theme::red(),
        AnnotationLevel::Warning => crate::ui::theme::yellow(),
        AnnotationLevel::Notice => crate::ui::theme::blue(),
    };
    let display_msg = if ann.title.is_empty() {
        ann.message.clone()
    } else {
        ann.title.clone()
    };
    let line = Line::from(vec![
        Span::styled("  \u{2502} ", Style::default().fg(color)),
        Span::styled(format!("{prefix} "), Style::default().fg(color)),
        Span::styled(
            format!("[{}] ", ann.check_name),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(display_msg, Style::default().fg(color)),
    ]);
    ListItem::new(line)
}

pub(super) fn comment_items(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<ListItem<'static>> {
    let card_bg = Style::default().bg(bg_comment_card());
    let bar = Span::styled("│ ", Style::default().fg(fg_comment_bar()));
    let mut items = Vec::new();

    // Top border
    items.push(
        ListItem::new(Line::from(Span::styled(
            "╭───",
            Style::default().fg(fg_comment_border()),
        )))
        .style(card_bg),
    );

    for (ci, comment) in thread.comments.iter().enumerate() {
        if ci > 0 {
            // Blank separator between comments
            items.push(ListItem::new(Line::from(bar.clone())).style(card_bg));
        }
        let indent = if ci > 0 { "  " } else { "" };
        let header = Line::from(vec![
            bar.clone(),
            Span::styled(
                format!("{indent}@{}", comment.author),
                Style::default()
                    .fg(fg_comment_header())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", format_datetime(&comment.created_at)),
                Style::default().fg(crate::ui::theme::dark_gray()),
            ),
        ]);
        items.push(ListItem::new(header).style(card_bg));
        let body_bar = if ci > 0 {
            Span::styled("│   ", Style::default().fg(fg_comment_bar()))
        } else {
            bar.clone()
        };
        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            Some(bg_comment_card()),
            comments_version,
            syntax_ctx,
        ) {
            for wrapped in wrap_line(md_line, body_width) {
                let mut spans = vec![body_bar.clone()];
                spans.extend(wrapped.spans);
                items.push(ListItem::new(Line::from(spans)).style(card_bg));
            }
        }
        if let Some(reactions) = reaction_summary_spans(&comment.reactions) {
            items.push(
                ListItem::new(Line::from(vec![body_bar.clone(), Span::raw(" ")])).style(card_bg),
            );
            items.push(ListItem::new(Line::from(reactions)).style(card_bg));
        }
    }

    // Bottom border
    items.push(
        ListItem::new(Line::from(Span::styled(
            "╰───",
            Style::default().fg(fg_comment_border()),
        )))
        .style(card_bg),
    );

    items
}

fn comment_thread_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> (
    Vec<CommentTarget>,
    Vec<Option<crate::types::ReactionTarget>>,
) {
    let mut reply_targets = Vec::new();
    let mut reaction_targets = Vec::new();
    let first_reply = thread
        .comments
        .first()
        .map(|comment| CommentTarget::Reply {
            comment_id: comment.id,
        })
        .unwrap_or(CommentTarget::None);
    let first_reaction = thread
        .comments
        .first()
        .map(|comment| crate::types::ReactionTarget::ReviewComment(comment.id));

    reply_targets.push(first_reply.clone());
    reaction_targets.push(first_reaction.clone());

    for (ci, comment) in thread.comments.iter().enumerate() {
        let comment_reply = CommentTarget::Reply {
            comment_id: comment.id,
        };
        let comment_reaction = Some(crate::types::ReactionTarget::ReviewComment(comment.id));

        if ci > 0 {
            reply_targets.push(comment_reply.clone());
            reaction_targets.push(comment_reaction.clone());
        }

        reply_targets.push(comment_reply.clone());
        reaction_targets.push(comment_reaction.clone());

        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            None,
            comments_version,
            syntax_ctx,
        ) {
            let wrapped_count = wrap_line(md_line, body_width).len();
            reply_targets.extend(std::iter::repeat_n(comment_reply.clone(), wrapped_count));
            reaction_targets.extend(std::iter::repeat_n(comment_reaction.clone(), wrapped_count));
        }

        if !comment.reactions.is_empty() {
            reply_targets.push(comment_reply.clone());
            reply_targets.push(comment_reply);
            reaction_targets.push(comment_reaction.clone());
            reaction_targets.push(comment_reaction);
        }
    }

    reply_targets.push(first_reply);
    reaction_targets.push(first_reaction);
    (reply_targets, reaction_targets)
}

#[cfg(test)]
fn comment_reaction_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<Option<crate::types::ReactionTarget>> {
    comment_thread_targets(thread, comments_version, syntax_ctx, wrap_width).1
}

#[cfg(test)]
fn comment_reply_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<CommentTarget> {
    comment_thread_targets(thread, comments_version, syntax_ctx, wrap_width).0
}

fn pending_comment_row_count(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> usize {
    let body_width = wrap_width.saturating_sub(2);
    let body_lines: usize = cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(bg_pending()),
        comments_version,
        syntax_ctx,
    )
    .into_iter()
    .map(|md_line| wrap_line(md_line, body_width).len())
    .sum();
    3 + body_lines
}

pub(super) fn pending_comment_items(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<ListItem<'static>> {
    let item_style = Style::default().bg(bg_pending());
    let mut items = Vec::new();

    items.push(
        ListItem::new(Line::from(Span::styled(
            "╭── pending",
            Style::default().fg(fg_pending_border()),
        )))
        .style(item_style),
    );

    let header = Line::from(vec![
        Span::styled("│ ", Style::default().fg(fg_pending_bar())),
        Span::styled(
            format!(
                "{} You (pending)",
                crate::ui::icons::pending_comment_symbol()
            ),
            Style::default()
                .fg(fg_pending_header())
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    items.push(ListItem::new(header).style(item_style));

    let bar = Span::styled("│ ", Style::default().fg(fg_pending_bar()));
    let body_width = wrap_width.saturating_sub(2);
    for md_line in cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(bg_pending()),
        comments_version,
        syntax_ctx,
    ) {
        for wrapped in wrap_line(md_line, body_width) {
            let mut spans = vec![bar.clone()];
            spans.extend(wrapped.spans);
            items.push(ListItem::new(Line::from(spans)).style(item_style));
        }
    }

    items.push(
        ListItem::new(Line::from(Span::styled(
            "╰─────",
            Style::default().fg(fg_pending_border()),
        )))
        .style(item_style),
    );

    items
}

enum UnifiedRow {
    LockSummaryHeader,
    LockSummaryUpdate(usize),
    LockSummaryAdded(usize),
    LockSummaryRemoved(usize),
    LockSummaryBlank,
    FileComment {
        thread_idx: usize,
        offset: usize,
    },
    FilePending {
        pending_idx: usize,
        offset: usize,
    },
    AdaptiveFold {
        line_idx: usize,
        hidden_count: usize,
    },
    DensityFold {
        line_idx: usize,
        hidden_count: usize,
    },
    Substitution {
        summary: String,
    },
    HunkSep,
    ClusterHeader {
        summary: String,
    },
    ExpandedContext {
        target: ContextExpandTarget,
        line_offset: usize,
        old_line: usize,
        new_line: usize,
        wrap_offset: usize,
    },
    HunkHeader {
        line_idx: usize,
        hunk_idx: usize,
    },
    IndentFold {
        block_count: usize,
    },
    MovedHeader {
        line_idx: usize,
    },
    DiffLine {
        line_idx: usize,
        wrap_offset: usize,
    },
    CiAnnotation {
        line_idx: usize,
        ann_idx: usize,
    },
    LineComment {
        thread_idx: usize,
        offset: usize,
    },
    LinePending {
        pending_idx: usize,
        offset: usize,
    },
    Truncated,
}

#[derive(Clone)]
struct CachedUnifiedLayout {
    rows: Arc<Vec<UnifiedRow>>,
    maps: DiffCursorMaps,
    hunk_review_hints: Arc<Vec<Option<&'static str>>>,
    /// Sorted `(row_idx, line_idx, hunk_idx)` entries for O(log H) sticky header lookup.
    hunk_header_rows: Arc<Vec<(usize, usize, usize)>>,
    overview_markers: Arc<Vec<(usize, crate::ui::scrollbar::OverviewMark)>>,
}

struct UnifiedLayoutCacheEntry {
    annotated: Arc<AnnotatedDiff>,
    hunk_breadcrumbs: Arc<Vec<Option<String>>>,
    file_index: usize,
    comment_wrap_width: usize,
    code_wrap_width: Option<usize>,
    density_mode: DensityMode,
    diff_ignore_whitespace: bool,
    truncated: bool,
    lock_summary_lines: usize,
    threads_len: usize,
    pending_len: usize,
    folds_fingerprint: u64,
    layout: CachedUnifiedLayout,
}

thread_local! {
    static UNIFIED_LAYOUT_CACHE: RefCell<Option<UnifiedLayoutCacheEntry>> = const { RefCell::new(None) };
}

fn unified_folds_fingerprint(
    file_index: usize,
    expanded_ranges: &HashMap<(usize, ContextExpandTarget), Vec<String>>,
    adaptive_fold_expanded: &HashSet<(usize, usize)>,
    indent_fold_expanded: &HashSet<(usize, usize)>,
    density_fold_expanded: &HashSet<(usize, usize)>,
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();

    let mut exp: Vec<(ContextExpandTarget, usize)> = expanded_ranges
        .iter()
        .filter(|((fi, _), _)| *fi == file_index)
        .map(|((_, target), lines)| (*target, lines.len()))
        .collect();
    exp.sort_unstable();
    exp.hash(&mut hasher);

    let mut adaptive: Vec<usize> = adaptive_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    adaptive.sort_unstable();
    adaptive.hash(&mut hasher);

    let mut indent: Vec<usize> = indent_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    indent.sort_unstable();
    indent.hash(&mut hasher);

    let mut density: Vec<usize> = density_fold_expanded
        .iter()
        .filter(|(fi, _)| *fi == file_index)
        .map(|(_, start)| *start)
        .collect();
    density.sort_unstable();
    density.hash(&mut hasher);

    hasher.finish()
}

fn cached_unified_layout(
    view: &UnifiedView<'_>,
    folds_fingerprint: u64,
) -> Option<CachedUnifiedLayout> {
    let file = &view.files[view.file_index];
    UNIFIED_LAYOUT_CACHE.with(|cell| {
        let borrow = cell.borrow();
        let entry = borrow.as_ref()?;
        if Arc::ptr_eq(&entry.annotated, &view.annotated)
            && Arc::ptr_eq(&entry.hunk_breadcrumbs, &view.hunk_breadcrumbs)
            && entry.file_index == view.file_index
            && entry.comment_wrap_width == view.comment_wrap_width
            && entry.code_wrap_width == view.code_wrap_width
            && entry.density_mode == view.density_mode
            && entry.diff_ignore_whitespace == view.diff_ignore_whitespace
            && entry.truncated == file.truncated
            && entry.lock_summary_lines == view.lock_summary_lines
            && entry.threads_len == view.threads_slice.len()
            && entry.pending_len == view.pending_slice.len()
            && entry.folds_fingerprint == folds_fingerprint
        {
            Some(entry.layout.clone())
        } else {
            None
        }
    })
}

fn build_unified_layout(view: &UnifiedView<'_>) -> CachedUnifiedLayout {
    let file = &view.files[view.file_index];
    let file_index = view.file_index;
    let annotated = &view.annotated;
    let hunk_breadcrumbs = &view.hunk_breadcrumbs;
    let syntax_ctx = Some((
        view.syntax_context.syntax_set(),
        view.syntax_context.theme(),
    ));
    let comment_wrap_width = view.comment_wrap_width;
    let comments_version = view.comments_version;
    let expanded = view.expanded_ranges;
    let mut expanded_hunks = None;

    let hunk_review_hints: Vec<Option<&'static str>> = if view.diff_ignore_whitespace {
        Vec::new()
    } else {
        file.hunks.iter().map(hunk_review_hint_label).collect()
    };

    let file_paths: Vec<String> = view.files.iter().map(|f| f.path.clone()).collect();
    let clusters = super::clusters::build_diff_clusters_with_paths(
        annotated,
        hunk_breadcrumbs,
        view.moved_code,
        file_index,
        &file_paths,
    );
    let cluster_start_map: HashMap<usize, &str> = clusters
        .iter()
        .map(|cluster| (cluster.start_hunk_idx, cluster.summary.as_str()))
        .collect();

    let mut rows: Vec<UnifiedRow> =
        Vec::with_capacity(annotated.lines.len() + view.lock_summary_lines + clusters.len() + 8);
    let mut cursor_targets: Vec<CommentTarget> = Vec::with_capacity(rows.capacity());
    let mut reaction_targets: Vec<Option<crate::types::ReactionTarget>> =
        Vec::with_capacity(rows.capacity());
    let mut moved_targets: Vec<Option<MovedJumpTarget>> = Vec::with_capacity(rows.capacity());
    let mut diff_line_cursor_map: HashMap<usize, usize> = HashMap::new();
    let mut fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut fold_preview_cursor_map: HashMap<usize, FoldPreviewTarget> = HashMap::new();
    let mut density_fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut adaptive_fold_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut hunk_header_cursor_map: HashMap<usize, usize> = HashMap::new();
    let mut context_expand_cursor_map: HashMap<usize, ContextExpandTarget> = HashMap::new();
    let mut expanded_context_cursor_map: HashMap<usize, ContextExpandTarget> = HashMap::new();
    let mut cluster_cursor_rows: Vec<usize> = Vec::new();
    let mut hunk_header_rows: Vec<(usize, usize, usize)> = Vec::new();
    let file_path = file.path.clone();

    let push_plain = |rows: &mut Vec<UnifiedRow>,
                      cursor_targets: &mut Vec<CommentTarget>,
                      reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>,
                      moved_targets: &mut Vec<Option<MovedJumpTarget>>,
                      row: UnifiedRow| {
        rows.push(row);
        cursor_targets.push(CommentTarget::None);
        reaction_targets.push(None);
        moved_targets.push(None);
    };

    if let Some(ref summary) = file.lock_file_summary {
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::LockSummaryHeader,
        );
        for idx in 0..summary.updates.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryUpdate(idx),
            );
        }
        for idx in 0..summary.added.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryAdded(idx),
            );
        }
        for idx in 0..summary.removed.len() {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::LockSummaryRemoved(idx),
            );
        }
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::LockSummaryBlank,
        );
    }

    if let Some(thread_indices) = annotated.comment_map.get(&usize::MAX) {
        for &ti in thread_indices {
            let thread = &view.threads_slice[ti];
            let (replies, reactions) =
                comment_thread_targets(thread, comments_version, syntax_ctx, comment_wrap_width);
            for (offset, (reply, reaction)) in replies.into_iter().zip(reactions).enumerate() {
                rows.push(UnifiedRow::FileComment {
                    thread_idx: ti,
                    offset,
                });
                cursor_targets.push(reply);
                reaction_targets.push(reaction);
                moved_targets.push(None);
            }
        }
    }
    if let Some(pending_indices) = annotated.pending_map.get(&usize::MAX) {
        for &pi in pending_indices {
            let pc = &view.pending_slice[pi];
            let count =
                pending_comment_row_count(pc, comments_version, syntax_ctx, comment_wrap_width);
            for offset in 0..count {
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::FilePending {
                        pending_idx: pi,
                        offset,
                    },
                );
            }
        }
    }

    // Pre-compute indent-only fold info
    let mut indent_fold_skip: HashSet<usize> = HashSet::new();
    let mut indent_fold_starts: HashMap<usize, usize> = HashMap::new();
    let mut indent_fold_block_start: HashMap<usize, usize> = HashMap::new();
    for block in &annotated.paired_blocks {
        let block_end = block.start + block.removed_count + block.added_count;
        let all_indent_only = (block.start..block_end).all(|i| annotated.lines[i].is_indent_only);
        if all_indent_only && block.removed_count + block.added_count > 0 {
            if !view
                .indent_fold_expanded
                .contains(&(file_index, block.start))
            {
                indent_fold_starts.insert(block.start, block.removed_count + block.added_count);
                for i in (block.start + 1)..block_end {
                    indent_fold_skip.insert(i);
                }
            } else {
                for i in block.start..block_end {
                    indent_fold_block_start.insert(i, block.start);
                }
            }
        }
    }

    let sub_map: HashMap<usize, String> = annotated
        .substitutions
        .iter()
        .filter_map(|s| {
            if s.block_index < annotated.paired_blocks.len() {
                let block_start = annotated.paired_blocks[s.block_index].start;
                let summary = s
                    .pairs
                    .iter()
                    .map(|(old, new)| format!("{old} → {new}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Some((block_start, summary))
            } else {
                None
            }
        })
        .collect();

    let (adaptive_runs, adaptive_expanded_line_to_start) = adaptive_hidden_runs_for_rendering(
        annotated,
        expanded,
        view.adaptive_fold_expanded,
        file_index,
    );
    let adaptive_skip: HashSet<usize> = adaptive_runs
        .iter()
        .flat_map(|(&start, &count)| (start + 1)..start + count)
        .collect();

    let density_all_runs = density_noise_runs(annotated, view.density_mode);
    let density_runs: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter_map(|(&start, &count)| {
            (!view.density_fold_expanded.contains(&(file_index, start))).then_some((start, count))
        })
        .collect();
    let density_skip: HashSet<usize> = density_runs
        .iter()
        .flat_map(|(&start, &count)| (start + 1)..start + count)
        .collect();
    let density_expanded_line_to_start: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter(|(start, _)| view.density_fold_expanded.contains(&(file_index, **start)))
        .flat_map(|(&start, &count)| (start..start + count).map(move |i| (i, start)))
        .collect();

    let mut hunk_count: usize = 0;
    let mut current_hunk_body_start: Option<usize> = None;
    let mut current_hunk_first_code: Option<usize> = None;
    let mut current_hunk_last_code: Option<usize> = None;
    for (line_idx, aline) in annotated.lines.iter().enumerate() {
        let current_idx = rows.len();
        if hunk_count > 0 && aline.kind != AnnotatedLineKind::HunkHeader {
            hunk_header_cursor_map.insert(current_idx, hunk_count - 1);
        }
        if indent_fold_skip.contains(&line_idx)
            || adaptive_skip.contains(&line_idx)
            || density_skip.contains(&line_idx)
        {
            continue;
        }
        if let Some(&hidden_count) = adaptive_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                current_idx,
                FoldPreviewTarget::Adaptive {
                    file_index,
                    start: line_idx,
                },
            );
            adaptive_fold_cursor_map.insert(current_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(current_idx);
            current_hunk_last_code = Some(current_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::AdaptiveFold {
                    line_idx,
                    hidden_count,
                },
            );
            continue;
        }
        if let Some(&hidden_count) = density_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                current_idx,
                FoldPreviewTarget::Density {
                    file_index,
                    start: line_idx,
                },
            );
            density_fold_cursor_map.insert(current_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(current_idx);
            current_hunk_last_code = Some(current_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::DensityFold {
                    line_idx,
                    hidden_count,
                },
            );
            continue;
        }
        if let Some(summary) = sub_map.get(&line_idx) {
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::Substitution {
                    summary: summary.clone(),
                },
            );
        }

        if aline.kind == AnnotatedLineKind::HunkHeader {
            if hunk_count > 0 {
                let prev_hunk = hunk_count - 1;
                if let Some(body_start) = current_hunk_body_start.take() {
                    record_hunk_body_expand_targets(
                        &mut context_expand_cursor_map,
                        prev_hunk,
                        body_start,
                        rows.len(),
                        current_hunk_first_code.take(),
                        current_hunk_last_code.take(),
                    );
                }
                let below_target = ContextExpandTarget::below(prev_hunk);
                if let Some(exp_lines) = expanded.get(&(file_index, below_target)) {
                    let hunks = expanded_hunks.get_or_insert_with(|| {
                        preprocess_hunks(&file.hunks, view.diff_ignore_whitespace)
                    });
                    let exp_range =
                        below_context_window(hunks.as_ref(), prev_hunk, exp_lines.len());
                    for (i, line) in exp_lines.iter().enumerate() {
                        let old_line = exp_range
                            .as_ref()
                            .map(|range| range.old_start + i)
                            .unwrap_or(i + 1);
                        let new_line = exp_range
                            .as_ref()
                            .map(|range| range.new_start + i)
                            .unwrap_or(i + 1);
                        let wrapped_rows = match view.code_wrap_width {
                            Some(width) => wrapped_code_row_count(
                                &format!(" {}", crate::types::replace_tabs(line)),
                                width,
                            ),
                            None => 1,
                        };
                        for wrap_offset in 0..wrapped_rows {
                            let row_idx = rows.len();
                            expanded_context_cursor_map.insert(row_idx, below_target);
                            push_plain(
                                &mut rows,
                                &mut cursor_targets,
                                &mut reaction_targets,
                                &mut moved_targets,
                                UnifiedRow::ExpandedContext {
                                    target: below_target,
                                    line_offset: i,
                                    old_line,
                                    new_line,
                                    wrap_offset,
                                },
                            );
                        }
                    }
                }
                let sep_row = rows.len();
                context_expand_cursor_map.insert(sep_row, below_target);
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::HunkSep,
                );
            }
            let above_target = ContextExpandTarget::above(hunk_count);
            if let Some(summary) = cluster_start_map.get(&hunk_count) {
                let row_idx = rows.len();
                cluster_cursor_rows.push(row_idx);
                hunk_header_cursor_map.insert(row_idx, hunk_count);
                context_expand_cursor_map.insert(row_idx, above_target);
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::ClusterHeader {
                        summary: (*summary).to_string(),
                    },
                );
            }
            if let Some(exp_lines) = expanded.get(&(file_index, above_target)) {
                let hunks = expanded_hunks.get_or_insert_with(|| {
                    preprocess_hunks(&file.hunks, view.diff_ignore_whitespace)
                });
                let exp_range =
                    expanded_context_window(hunks.as_ref(), hunk_count, exp_lines.len());
                for (i, line) in exp_lines.iter().enumerate() {
                    let old_line = exp_range
                        .as_ref()
                        .map(|range| range.old_start + i)
                        .unwrap_or(i + 1);
                    let new_line = exp_range
                        .as_ref()
                        .map(|range| range.new_start + i)
                        .unwrap_or(i + 1);
                    let wrapped_rows = match view.code_wrap_width {
                        Some(width) => wrapped_code_row_count(
                            &format!(" {}", crate::types::replace_tabs(line)),
                            width,
                        ),
                        None => 1,
                    };
                    for wrap_offset in 0..wrapped_rows {
                        let row_idx = rows.len();
                        expanded_context_cursor_map.insert(row_idx, above_target);
                        push_plain(
                            &mut rows,
                            &mut cursor_targets,
                            &mut reaction_targets,
                            &mut moved_targets,
                            UnifiedRow::ExpandedContext {
                                target: above_target,
                                line_offset: i,
                                old_line,
                                new_line,
                                wrap_offset,
                            },
                        );
                    }
                }
            }
            let hunk_idx = hunk_count;
            hunk_count += 1;
            let row_idx = rows.len();
            hunk_header_cursor_map.insert(row_idx, hunk_idx);
            context_expand_cursor_map.insert(row_idx, above_target);
            hunk_header_rows.push((row_idx, line_idx, hunk_idx));
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::HunkHeader { line_idx, hunk_idx },
            );
            current_hunk_body_start = Some(rows.len());
            current_hunk_first_code = None;
            current_hunk_last_code = None;
        } else if let Some(&block_count) = indent_fold_starts.get(&line_idx) {
            let row_idx = rows.len();
            fold_preview_cursor_map.insert(
                row_idx,
                FoldPreviewTarget::Indent {
                    file_index,
                    start: line_idx,
                },
            );
            fold_cursor_map.insert(row_idx, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(row_idx);
            current_hunk_last_code = Some(row_idx);
            push_plain(
                &mut rows,
                &mut cursor_targets,
                &mut reaction_targets,
                &mut moved_targets,
                UnifiedRow::IndentFold { block_count },
            );
        } else {
            let row_idx = rows.len();
            if let Some(&block_start) = indent_fold_block_start.get(&line_idx) {
                fold_cursor_map.insert(row_idx, (file_index, block_start));
            }
            if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                density_fold_cursor_map.insert(row_idx, (file_index, run_start));
            }
            if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                adaptive_fold_cursor_map.insert(row_idx, (file_index, run_start));
            }
            if view.moved_code.block(file_index, aline.diff_idx).is_some() {
                let moved_target =
                    view.moved_code
                        .partner(file_index, aline.diff_idx)
                        .map(|partner| MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                rows.push(UnifiedRow::MovedHeader { line_idx });
                cursor_targets.push(CommentTarget::None);
                reaction_targets.push(None);
                moved_targets.push(moved_target);
            }

            let line_row_idx = rows.len();
            diff_line_cursor_map.insert(aline.diff_idx, line_row_idx);
            current_hunk_first_code.get_or_insert(line_row_idx);
            let comment_target = match aline.kind {
                AnnotatedLineKind::Added | AnnotatedLineKind::Context => {
                    if let Some(line) = aline.new_line {
                        CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                }
                AnnotatedLineKind::Removed => {
                    if let Some(line) = aline.old_line {
                        CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        }
                    } else {
                        CommentTarget::None
                    }
                }
                _ => CommentTarget::None,
            };
            let moved_target = view
                .moved_code
                .partner(file_index, aline.diff_idx)
                .map(|partner| MovedJumpTarget {
                    file_index: partner.partner_file_index,
                    diff_idx: partner.partner_diff_idx,
                });
            let wrapped_rows = match view.code_wrap_width {
                Some(width) => wrapped_code_row_count(&aline.content, width),
                None => 1,
            };
            for wrap_offset in 0..wrapped_rows {
                let wrapped_row_idx = rows.len();
                if wrap_offset > 0 {
                    if let Some(&block_start) = indent_fold_block_start.get(&line_idx) {
                        fold_cursor_map.insert(wrapped_row_idx, (file_index, block_start));
                    }
                    if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                        density_fold_cursor_map.insert(wrapped_row_idx, (file_index, run_start));
                    }
                    if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                        adaptive_fold_cursor_map.insert(wrapped_row_idx, (file_index, run_start));
                    }
                }
                rows.push(UnifiedRow::DiffLine {
                    line_idx,
                    wrap_offset,
                });
                cursor_targets.push(comment_target.clone());
                reaction_targets.push(None);
                moved_targets.push(moved_target);
                current_hunk_last_code = Some(wrapped_row_idx);
            }

            for ann_idx in 0..aline.ci_annotations.len() {
                push_plain(
                    &mut rows,
                    &mut cursor_targets,
                    &mut reaction_targets,
                    &mut moved_targets,
                    UnifiedRow::CiAnnotation { line_idx, ann_idx },
                );
            }
            if let Some(thread_indices) = annotated.comment_map.get(&aline.diff_idx) {
                for &ti in thread_indices {
                    let thread = &view.threads_slice[ti];
                    let (replies, reactions) = comment_thread_targets(
                        thread,
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    for (offset, (reply, reaction)) in
                        replies.into_iter().zip(reactions).enumerate()
                    {
                        rows.push(UnifiedRow::LineComment {
                            thread_idx: ti,
                            offset,
                        });
                        cursor_targets.push(reply);
                        reaction_targets.push(reaction);
                        moved_targets.push(None);
                    }
                }
            }
            if let Some(pending_indices) = annotated.pending_map.get(&aline.diff_idx) {
                for &pi in pending_indices {
                    let pc = &view.pending_slice[pi];
                    let count = pending_comment_row_count(
                        pc,
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    for offset in 0..count {
                        push_plain(
                            &mut rows,
                            &mut cursor_targets,
                            &mut reaction_targets,
                            &mut moved_targets,
                            UnifiedRow::LinePending {
                                pending_idx: pi,
                                offset,
                            },
                        );
                    }
                }
            }
        }
    }

    if hunk_count > 0 {
        let last_hunk = hunk_count - 1;
        if let Some(body_start) = current_hunk_body_start.take() {
            record_hunk_body_expand_targets(
                &mut context_expand_cursor_map,
                last_hunk,
                body_start,
                rows.len(),
                current_hunk_first_code.take(),
                current_hunk_last_code.take(),
            );
        }
        let tail_target = ContextExpandTarget::below(last_hunk);
        if let Some(exp_lines) = expanded.get(&(file_index, tail_target)) {
            let hunks = expanded_hunks
                .get_or_insert_with(|| preprocess_hunks(&file.hunks, view.diff_ignore_whitespace));
            let exp_range = below_context_window(hunks.as_ref(), last_hunk, exp_lines.len());
            for (i, line) in exp_lines.iter().enumerate() {
                let old_line = exp_range
                    .as_ref()
                    .map(|range| range.old_start + i)
                    .unwrap_or(i + 1);
                let new_line = exp_range
                    .as_ref()
                    .map(|range| range.new_start + i)
                    .unwrap_or(i + 1);
                let wrapped_rows = match view.code_wrap_width {
                    Some(width) => wrapped_code_row_count(
                        &format!(" {}", crate::types::replace_tabs(line)),
                        width,
                    ),
                    None => 1,
                };
                for wrap_offset in 0..wrapped_rows {
                    let row_idx = rows.len();
                    expanded_context_cursor_map.insert(row_idx, tail_target);
                    push_plain(
                        &mut rows,
                        &mut cursor_targets,
                        &mut reaction_targets,
                        &mut moved_targets,
                        UnifiedRow::ExpandedContext {
                            target: tail_target,
                            line_offset: i,
                            old_line,
                            new_line,
                            wrap_offset,
                        },
                    );
                }
            }
        }
    }

    if file.truncated {
        push_plain(
            &mut rows,
            &mut cursor_targets,
            &mut reaction_targets,
            &mut moved_targets,
            UnifiedRow::Truncated,
        );
    }

    let maps = DiffCursorMaps {
        indent_fold: Arc::new(fold_cursor_map),
        fold_preview: Arc::new(fold_preview_cursor_map),
        density_fold: Arc::new(density_fold_cursor_map),
        adaptive_fold: Arc::new(adaptive_fold_cursor_map),
        fold_anchor: Arc::new(HashMap::new()),
        hunk_header: Arc::new(hunk_header_cursor_map),
        context_expand: Arc::new(context_expand_cursor_map),
        expanded_context: Arc::new(expanded_context_cursor_map),
        cluster_rows: Arc::new(cluster_cursor_rows),
        comments: Arc::new(cursor_targets),
        left_comments: Arc::new(Vec::new()),
        reactions: Arc::new(reaction_targets),
        moved: Arc::new(moved_targets),
        diff_lines: Arc::new(diff_line_cursor_map),
    };

    let overview_markers: Vec<(usize, crate::ui::scrollbar::OverviewMark)> = rows
        .iter()
        .enumerate()
        .filter_map(|(row_idx, row)| match row {
            UnifiedRow::DiffLine { line_idx, .. } => match annotated.lines[*line_idx].kind {
                AnnotatedLineKind::Added => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Added))
                }
                AnnotatedLineKind::Removed => {
                    Some((row_idx, crate::ui::scrollbar::OverviewMark::Removed))
                }
                _ => None,
            },
            UnifiedRow::CiAnnotation { .. } => {
                Some((row_idx, crate::ui::scrollbar::OverviewMark::CiError))
            }
            UnifiedRow::FileComment { .. }
            | UnifiedRow::FilePending { .. }
            | UnifiedRow::LineComment { .. }
            | UnifiedRow::LinePending { .. } => {
                Some((row_idx, crate::ui::scrollbar::OverviewMark::Comment))
            }
            _ => None,
        })
        .collect();

    CachedUnifiedLayout {
        rows: Arc::new(rows),
        maps,
        hunk_review_hints: Arc::new(hunk_review_hints),
        hunk_header_rows: Arc::new(hunk_header_rows),
        overview_markers: Arc::new(overview_markers),
    }
}

fn get_or_build_unified_layout(view: &UnifiedView<'_>) -> CachedUnifiedLayout {
    let folds_fingerprint = unified_folds_fingerprint(
        view.file_index,
        view.expanded_ranges,
        view.adaptive_fold_expanded,
        view.indent_fold_expanded,
        view.density_fold_expanded,
    );
    if let Some(cached) = cached_unified_layout(view, folds_fingerprint) {
        return cached;
    }

    let layout = build_unified_layout(view);
    let file = &view.files[view.file_index];
    UNIFIED_LAYOUT_CACHE.with(|cell| {
        *cell.borrow_mut() = Some(UnifiedLayoutCacheEntry {
            annotated: Arc::clone(&view.annotated),
            hunk_breadcrumbs: Arc::clone(&view.hunk_breadcrumbs),
            file_index: view.file_index,
            comment_wrap_width: view.comment_wrap_width,
            code_wrap_width: view.code_wrap_width,
            density_mode: view.density_mode,
            diff_ignore_whitespace: view.diff_ignore_whitespace,
            truncated: file.truncated,
            lock_summary_lines: view.lock_summary_lines,
            threads_len: view.threads_slice.len(),
            pending_len: view.pending_slice.len(),
            folds_fingerprint,
            layout: layout.clone(),
        });
    });
    layout
}

struct UnifiedView<'a> {
    files: &'a [DiffFile],
    file_index: usize,
    syntax: &'a SyntaxReference,
    syntax_context: &'a dyn SyntaxContext,
    comments_version: usize,
    threads_slice: &'a [CommentThread],
    pending_slice: &'a [PendingReviewComment],
    hidden_comment_lines: Option<(HashSet<u64>, HashSet<u64>)>,
    annotated: Arc<AnnotatedDiff>,
    hunk_breadcrumbs: Arc<Vec<Option<String>>>,
    file_highlights: Arc<super::syntax::FileHighlights>,
    diff_query: String,
    focus_match_idx: Option<usize>,
    diff_search_active: bool,
    subheader: Option<Line<'static>>,
    search_line: Line<'static>,
    focused: bool,
    diff_scroll: usize,
    diff_h_scroll: usize,
    diff_cursor: usize,
    comment_selection_anchor: Option<usize>,
    expanded_ranges: &'a HashMap<(usize, ContextExpandTarget), Vec<String>>,
    adaptive_fold_expanded: &'a HashSet<(usize, usize)>,
    indent_fold_expanded: &'a HashSet<(usize, usize)>,
    density_mode: DensityMode,
    density_fold_expanded: &'a HashSet<(usize, usize)>,
    moved_code: &'a MovedCodeMap,
    diff_ignore_whitespace: bool,
    show_whitespace: bool,
    line_length_indicator: Option<usize>,
    diff_comments: &'a HashMap<String, Vec<CommentThread>>,
    hide_resolved_comments: bool,
    ci_annotation_map: &'a CiAnnotationMap,
    lock_summary_lines: usize,
    dual_ln: bool,
    ln_w: usize,
    ln_col_width: u16,
    gutter_width: u16,
    comment_wrap_width: usize,
    code_wrap_width: Option<usize>,
}

fn render_unified(
    frame: &mut Frame,
    view: UnifiedView<'_>,
    area: ratatui::layout::Rect,
) -> (DiffCursorMaps, usize) {
    let layout = get_or_build_unified_layout(&view);
    let total_items = layout.rows.len();

    let UnifiedView {
        files,
        file_index,
        syntax,
        syntax_context,
        comments_version,
        threads_slice,
        pending_slice,
        hidden_comment_lines,
        annotated,
        hunk_breadcrumbs,
        file_highlights,
        diff_query,
        focus_match_idx,
        diff_search_active,
        subheader,
        search_line,
        focused,
        diff_scroll,
        diff_h_scroll,
        diff_cursor,
        comment_selection_anchor,
        expanded_ranges,
        adaptive_fold_expanded: _,
        indent_fold_expanded: _,
        density_mode,
        density_fold_expanded: _,
        moved_code,
        diff_ignore_whitespace,
        show_whitespace,
        line_length_indicator,
        diff_comments,
        hide_resolved_comments,
        ci_annotation_map,
        lock_summary_lines: _,
        dual_ln,
        ln_w,
        ln_col_width,
        gutter_width,
        comment_wrap_width,
        code_wrap_width,
    } = view;
    let file = &files[file_index];
    let border_style = review_border(focused);
    let syntax_ctx = Some((syntax_context.syntax_set(), syntax_context.theme()));
    let has_search = !diff_query.is_empty();
    let rows = layout.rows.as_slice();
    let hunk_review_hints = layout.hunk_review_hints.as_slice();
    let hunk_header_rows = layout.hunk_header_rows.as_slice();

    // borders (2) + dedicated file-header strip (1) + optional context strip + optional search row
    let pre_inner_h = area
        .height
        .saturating_sub(3 + u16::from(subheader.is_some())) as usize;
    let pre_vis_h = if diff_search_active {
        pre_inner_h.saturating_sub(1)
    } else {
        pre_inner_h
    };
    let pre_max_scroll = total_items.saturating_sub(pre_vis_h);
    let pre_scroll = diff_scroll.min(pre_max_scroll);
    let vis_end = (pre_scroll + pre_vis_h).min(total_items);

    let (total_match_count, mut running_match_idx) = if has_search {
        let mut total = 0usize;
        let mut before_scroll = 0usize;
        for (row_idx, row) in rows.iter().enumerate() {
            if let UnifiedRow::DiffLine {
                line_idx,
                wrap_offset: 0,
            } = row
                && contains_case_insensitive_lower(&annotated.lines[*line_idx].content, &diff_query)
            {
                total += 1;
                if row_idx < pre_scroll {
                    before_scroll += 1;
                }
            }
        }
        (total, before_scroll)
    } else {
        (0, 0)
    };

    // O(log H) sticky hunk header lookup
    let first_header_at_or_after = hunk_header_rows
        .partition_point(|&(row_idx, _, _)| should_update_sticky_header(row_idx, pre_scroll));
    let top_row_is_hunk_header = hunk_header_rows
        .get(first_header_at_or_after)
        .is_some_and(|&(row_idx, _, _)| row_idx == pre_scroll);
    let cursor_on_top_row = focused && diff_cursor == pre_scroll;
    let show_sticky_header = !top_row_is_hunk_header && !cursor_on_top_row;
    let (sticky_header, sticky_breadcrumb) = if first_header_at_or_after > 0 {
        let (_, line_idx, hunk_idx) = hunk_header_rows[first_header_at_or_after - 1];
        (
            Some(annotated.lines[line_idx].content.as_str()),
            hunk_breadcrumbs.get(hunk_idx).and_then(|b| b.as_deref()),
        )
    } else {
        (None, None)
    };

    let ln_style = Style::default().fg(fg_line_number());
    let ln_empty: String = " ".repeat(ln_col_width as usize);
    let ln_empty_item = ListItem::new(Span::styled(ln_empty.clone(), ln_style));
    let ln_empty_cursor_item = ListItem::new(Span::styled(
        ln_empty,
        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
    ));
    let expanded_bg = crate::ui::theme::expanded_context_bg();
    let expanded_ln_style = Style::default()
        .fg(crate::ui::theme::expanded_context_ln())
        .bg(expanded_bg);

    #[derive(Clone, Copy)]
    struct GutterCell {
        fg: Color,
        bg: Color,
        bar: &'static str,
        sign: &'static str,
        sign_bg: Option<Color>,
    }

    let vis_len = vis_end.saturating_sub(pre_scroll);
    let mut items: Vec<ListItem> = Vec::with_capacity(vis_len);
    let mut ln_items: Vec<ListItem> = Vec::with_capacity(vis_len);
    let mut gutter_colors: Vec<Option<GutterCell>> = Vec::with_capacity(vis_len);
    let mut fold_anchor_cursor_map: HashMap<usize, (usize, usize)> = HashMap::new();

    let h_scroll = diff_h_scroll;
    let code_col_width = area
        .width
        .saturating_sub(2 + gutter_width + 1 + ln_col_width) as usize;
    let mut any_right_overflow = false;
    let cursor = diff_cursor;
    let sel_range = if focused {
        comment_selection_anchor.map(|a| (a.min(cursor), a.max(cursor)))
    } else {
        None
    };
    let mut cursor_handled = false;

    // Cache materialized multi-line comment / pending / wrapped diff items across adjacent visible rows
    let mut cached_comment_items: Option<(usize, Vec<ListItem<'static>>)> = None;
    let mut cached_pending_items: Option<(usize, Vec<ListItem<'static>>)> = None;
    let mut cached_wrapped_diff_line: Option<(usize, Vec<Line<'static>>, bool, bool)> = None;

    for (vis_offset, row) in rows[pre_scroll..vis_end].iter().enumerate() {
        let current_idx = pre_scroll + vis_offset;
        let is_cursor = focused && current_idx == cursor;
        let is_selected = sel_range.is_some_and(|(s, e)| current_idx >= s && current_idx <= e);

        match row {
            UnifiedRow::LockSummaryHeader => {
                if let Some(ref summary) = file.lock_file_summary {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let header = Line::from(vec![
                        Span::styled(
                            " Lock file summary ",
                            Style::default()
                                .fg(crate::ui::theme::cyan())
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(
                                "({} updated, {} added, {} removed)",
                                summary.updates.len(),
                                summary.added.len(),
                                summary.removed.len(),
                            ),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(header);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryUpdate(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(upd) = summary.updates.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let (label_color, arrow_color) = match upd.change_type {
                        crate::pipeline::lockfile::VersionChange::Major => {
                            (crate::ui::theme::red(), crate::ui::theme::red())
                        }
                        crate::pipeline::lockfile::VersionChange::Minor => {
                            (crate::ui::theme::yellow(), crate::ui::theme::yellow())
                        }
                        _ => (crate::ui::theme::dark_gray(), crate::ui::theme::dark_gray()),
                    };
                    let label = upd.change_type.label();
                    let mut spans = vec![
                        Span::styled("   ", Style::default()),
                        Span::styled(&upd.name, Style::default().fg(crate::ui::theme::white())),
                        Span::styled(
                            format!(" {} ", upd.from),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                        Span::styled("\u{2192} ", Style::default().fg(arrow_color)),
                        Span::styled(
                            upd.to.clone(),
                            Style::default().fg(crate::ui::theme::white()),
                        ),
                    ];
                    if !label.is_empty() {
                        spans.push(Span::styled(
                            format!(" ({label})"),
                            Style::default().fg(label_color),
                        ));
                    }
                    let mut item = ListItem::new(Line::from(spans));
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryAdded(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(pkg) = summary.added.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let line = Line::from(vec![
                        Span::styled("   + ", Style::default().fg(crate::ui::theme::green())),
                        Span::styled(&pkg.name, Style::default().fg(crate::ui::theme::green())),
                        Span::styled(
                            format!(" {}", pkg.version),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(line);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryRemoved(idx) => {
                if let Some(ref summary) = file.lock_file_summary
                    && let Some(pkg) = summary.removed.get(*idx)
                {
                    if is_cursor {
                        cursor_handled = true;
                    }
                    ln_items.push(if is_cursor {
                        ln_empty_cursor_item.clone()
                    } else {
                        ln_empty_item.clone()
                    });
                    let line = Line::from(vec![
                        Span::styled("   - ", Style::default().fg(crate::ui::theme::red())),
                        Span::styled(&pkg.name, Style::default().fg(crate::ui::theme::red())),
                        Span::styled(
                            format!(" {}", pkg.version),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ),
                    ]);
                    let mut item = ListItem::new(line);
                    if is_cursor {
                        item = item.style(Style::default().bg(cursor_bg()));
                    }
                    items.push(item);
                }
            }
            UnifiedRow::LockSummaryBlank => {
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                let mut item = ListItem::new(Line::from(Span::raw("")));
                if is_cursor {
                    item = item.style(Style::default().bg(cursor_bg()));
                }
                items.push(item);
            }
            UnifiedRow::FileComment { thread_idx, offset } => {
                if cached_comment_items
                    .as_ref()
                    .is_none_or(|(ti, _)| *ti != *thread_idx)
                {
                    let rendered = comment_items(
                        &threads_slice[*thread_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_comment_items = Some((*thread_idx, rendered));
                }
                let ci = cached_comment_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                items.push(if is_cursor {
                    ci.style(Style::default().bg(cursor_bg()))
                } else {
                    ci
                });
            }
            UnifiedRow::FilePending {
                pending_idx,
                offset,
            } => {
                if cached_pending_items
                    .as_ref()
                    .is_none_or(|(pi, _)| *pi != *pending_idx)
                {
                    let rendered = pending_comment_items(
                        &pending_slice[*pending_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_pending_items = Some((*pending_idx, rendered));
                }
                let pi_item = cached_pending_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                if is_cursor {
                    cursor_handled = true;
                }
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
                items.push(if is_cursor {
                    pi_item.style(Style::default().bg(cursor_bg()))
                } else {
                    pi_item
                });
            }
            UnifiedRow::AdaptiveFold {
                line_idx,
                hidden_count,
            } => {
                fold_anchor_cursor_map.insert(
                    current_idx,
                    (annotated.lines[*line_idx].diff_idx, vis_offset),
                );
                let text = format!(" ⋯ {} lines ⋯", hidden_count);
                let (style, row_bg, ln_s) = if is_selected {
                    (
                        Style::default()
                            .fg(super::syntax::fg_fold())
                            .bg(bg_range_selection()),
                        bg_range_selection(),
                        Style::default().fg(fg_ln_cursor()).bg(bg_range_selection()),
                    )
                } else if is_cursor {
                    (
                        fold_placeholder_style(true),
                        cursor_bg(),
                        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
                    )
                } else {
                    let s = fold_placeholder_style(false);
                    (s, bg_fold(), s)
                };
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(
                    ListItem::new(Line::from(Span::styled(text, style)))
                        .style(Style::default().bg(row_bg)),
                );
                ln_items.push(
                    ListItem::new(Span::styled(fold_placeholder_gutter(ln_col_width), ln_s))
                        .style(Style::default().bg(row_bg)),
                );
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: bg_fold(),
                    bg: bg_fold(),
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(bg_fold()),
                }));
            }
            UnifiedRow::DensityFold {
                line_idx,
                hidden_count,
            } => {
                let line_idx = *line_idx;
                let hidden_count = *hidden_count;
                let is_signal = density_mode == DensityMode::Signal;
                let (text, mut style, ln_text, ln_s) = if is_signal {
                    let (peek_offset, peek) =
                        density_signal_peek_for_run(&annotated.lines, line_idx, hidden_count);
                    let peek_line = &annotated.lines[line_idx + peek_offset];
                    fold_anchor_cursor_map.insert(current_idx, (peek_line.diff_idx, vis_offset));
                    (
                        format!(
                            "{} · {peek}",
                            density_change_summary(
                                &annotated.lines[line_idx..line_idx + hidden_count]
                            )
                        ),
                        fold_peek_style(is_cursor),
                        fold_peek_gutter(ln_col_width, peek_line.old_line.or(peek_line.new_line)),
                        fold_peek_gutter_style(is_cursor),
                    )
                } else {
                    (
                        density_placeholder_label(density_mode, hidden_count),
                        fold_placeholder_style(is_cursor),
                        fold_placeholder_gutter(ln_col_width),
                        fold_placeholder_style(is_cursor),
                    )
                };
                let row_bg = if is_selected {
                    style = style.bg(bg_range_selection());
                    Some(bg_range_selection())
                } else if is_cursor {
                    Some(cursor_bg())
                } else if !is_signal {
                    Some(bg_fold())
                } else {
                    None
                };
                let mut item = ListItem::new(Line::from(Span::styled(text, style)));
                if let Some(bg) = row_bg {
                    item = item.style(Style::default().bg(bg));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(item);
                let effective_ln_s = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    ln_s
                };
                let mut ln_item = ListItem::new(Span::styled(ln_text, effective_ln_s));
                if let Some(bg) = row_bg {
                    ln_item = ln_item.style(Style::default().bg(bg));
                }
                ln_items.push(ln_item);
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                if is_signal {
                    let (fg, bg, ch) = fold_peek_bar_colors();
                    gutter_colors.push(Some(GutterCell {
                        fg,
                        bg,
                        bar: ch,
                        sign: " ",
                        sign_bg: None,
                    }));
                } else {
                    gutter_colors.push(Some(GutterCell {
                        fg: bg_fold(),
                        bg: bg_fold(),
                        bar: " ",
                        sign: " ",
                        sign_bg: Some(bg_fold()),
                    }));
                }
            }
            UnifiedRow::Substitution { summary } => {
                let sub_text = format!(" {} {summary}", crate::ui::icons::substitution_symbol());
                let sub_style = Style::default().fg(crate::ui::theme::substitution_fg());
                items.push(ListItem::new(Line::from(Span::styled(sub_text, sub_style))));
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default(),
                )));
            }
            UnifiedRow::HunkSep => {
                let sep_bg = crate::ui::theme::surface_subtle();
                items.push(ListItem::new(Line::from("")).style(Style::default().bg(sep_bg)));
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default().bg(sep_bg),
                )));
            }
            UnifiedRow::ClusterHeader { summary } => {
                let style = Style::default()
                    .fg(crate::ui::theme::cluster_header_fg())
                    .add_modifier(Modifier::BOLD);
                let mut item = ListItem::new(Line::from(Span::styled(summary.clone(), style)));
                if is_cursor {
                    item = item.style(Style::default().bg(cursor_bg()));
                    cursor_handled = true;
                }
                items.push(item);
                ln_items.push(if is_cursor {
                    ln_empty_cursor_item.clone()
                } else {
                    ln_empty_item.clone()
                });
            }
            UnifiedRow::ExpandedContext {
                target,
                line_offset,
                old_line,
                new_line,
                wrap_offset,
            } => {
                let line_text = expanded_ranges
                    .get(&(file_index, *target))
                    .and_then(|lines| lines.get(*line_offset))
                    .map(String::as_str)
                    .unwrap_or("");
                let line_text = crate::types::replace_tabs(line_text);
                let ln_text = if *wrap_offset > 0 {
                    let w = (ln_col_width as usize).saturating_sub(1);
                    if w > 0 {
                        format!("{:>w$} ", "↪")
                    } else {
                        "↪".to_string()
                    }
                } else if dual_ln {
                    format!("{:>w$} {:>w$}", old_line, new_line, w = ln_w)
                } else {
                    format!("{:>w$} ", new_line, w = ln_w)
                };
                let ln_s = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    expanded_ln_style
                };
                ln_items.push(ListItem::new(Span::styled(ln_text, ln_s)));
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: expanded_bg,
                    bg: expanded_bg,
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(expanded_bg),
                }));
                let highlighted_spans =
                    cached_highlight(&line_text, syntax, syntax_context, Some(expanded_bg), true);
                let mut exp_spans = Vec::with_capacity(highlighted_spans.len() + 1);
                exp_spans.push(Span::styled(" ", Style::default().bg(expanded_bg)));
                exp_spans.extend(highlighted_spans);
                let exp_line = Line::from(exp_spans);
                let content = match code_wrap_width {
                    Some(width) => wrap_styled_code_line(exp_line, width)
                        .get(*wrap_offset)
                        .cloned()
                        .unwrap_or_default(),
                    None => {
                        let (clipped, overflow) =
                            clip_line_horizontal(exp_line, h_scroll, code_col_width);
                        any_right_overflow |= overflow;
                        clipped
                    }
                };
                let content = if is_selected {
                    selection_highlight_line(content, bg_range_selection())
                } else if is_cursor {
                    cursor_highlight_line(content)
                } else {
                    content
                };
                let mut exp_item = ListItem::new(content);
                if is_selected {
                    exp_item = exp_item.style(Style::default().bg(bg_range_selection()));
                    cursor_handled = true;
                } else if is_cursor {
                    exp_item = exp_item.style(Style::default().bg(cursor_bg()));
                    cursor_handled = true;
                } else {
                    exp_item = exp_item.style(Style::default().bg(expanded_bg));
                }
                items.push(exp_item);
            }
            UnifiedRow::HunkHeader { line_idx, hunk_idx } => {
                let aline = &annotated.lines[*line_idx];
                fold_anchor_cursor_map.insert(current_idx, (aline.diff_idx, vis_offset));
                let content_w = area
                    .width
                    .saturating_sub(2 + gutter_width + 1 + ln_col_width);
                let bc = hunk_breadcrumbs.get(*hunk_idx).and_then(|b| b.as_deref());
                let header_badge = hunk_review_hints.get(*hunk_idx).copied().flatten();
                let effective_hunks = preprocess_hunks(&file.hunks, diff_ignore_whitespace);
                let hidden_gap = remaining_hidden_gap(
                    effective_hunks.as_ref(),
                    expanded_ranges,
                    file_index,
                    *hunk_idx,
                );
                let header_line = hunk_header_line_with_badge_and_gap(
                    &aline.content,
                    content_w,
                    bc,
                    header_badge,
                    hidden_gap,
                );
                let header_line = if is_selected {
                    selection_highlight_line(header_line, bg_range_selection())
                } else if is_cursor {
                    cursor_highlight_line(header_line)
                } else {
                    header_line
                };
                let mut header_item = ListItem::new(header_line);
                if is_selected {
                    header_item = header_item.style(Style::default().bg(bg_range_selection()));
                } else if is_cursor {
                    header_item = header_item.style(Style::default().bg(cursor_bg()));
                } else {
                    header_item = header_item.style(Style::default().bg(bg_hunk_header()));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(header_item);
                let ln_sep_style = Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header());
                let ln_header_style = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(bg_range_selection())
                } else if is_cursor {
                    Style::default().fg(fg_ln_cursor()).bg(cursor_bg())
                } else {
                    ln_sep_style
                };
                let ln_sep: String = "─".repeat(ln_col_width as usize);
                ln_items.push(ListItem::new(Span::styled(ln_sep, ln_header_style)));
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: fg_hunk_sep(),
                    bg: bg_hunk_header(),
                    bar: "─",
                    sign: "─",
                    sign_bg: Some(bg_hunk_header()),
                }));
            }
            UnifiedRow::IndentFold { block_count } => {
                let fold_text = format!(" ⋯ {} re-indented lines ⋯", block_count / 2);
                let (fold_style, row_bg, ln_s) = if is_selected {
                    (
                        Style::default()
                            .fg(super::syntax::fg_fold())
                            .bg(bg_range_selection()),
                        bg_range_selection(),
                        Style::default().fg(fg_ln_cursor()).bg(bg_range_selection()),
                    )
                } else if is_cursor {
                    (
                        fold_placeholder_style(true),
                        cursor_bg(),
                        Style::default().fg(fg_ln_cursor()).bg(cursor_bg()),
                    )
                } else {
                    let s = fold_placeholder_style(false);
                    (s, bg_fold(), s)
                };
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(
                    ListItem::new(Line::from(Span::styled(fold_text, fold_style)))
                        .style(Style::default().bg(row_bg)),
                );
                ln_items.push(
                    ListItem::new(Span::styled(fold_placeholder_gutter(ln_col_width), ln_s))
                        .style(Style::default().bg(row_bg)),
                );
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(Some(GutterCell {
                    fg: bg_fold(),
                    bg: bg_fold(),
                    bar: " ",
                    sign: " ",
                    sign_bg: Some(bg_fold()),
                }));
            }
            UnifiedRow::MovedHeader { line_idx } => {
                let aline = &annotated.lines[*line_idx];
                if let Some(block) = moved_code.block(file_index, aline.diff_idx) {
                    let partner_path = &files[block.partner_file_index].path;
                    let label = moved_block_label(aline.kind, &file.path, partner_path, block);
                    items.push(ListItem::new(Line::from(Span::styled(
                        format!(" {label}"),
                        Style::default().fg(crate::ui::theme::dark_gray()),
                    ))));
                } else {
                    items.push(ListItem::new(Line::default()));
                }
                ln_items.push(ListItem::new(Span::styled(
                    " ".repeat(ln_col_width as usize),
                    Style::default().fg(crate::ui::theme::dark_gray()),
                )));
            }
            UnifiedRow::DiffLine {
                line_idx,
                wrap_offset,
            } => {
                let line_idx = *line_idx;
                let wrap_offset = *wrap_offset;
                let aline = &annotated.lines[line_idx];
                let format_ln = |old: Option<u64>, new: Option<u64>| -> String {
                    if dual_ln {
                        match (old, new) {
                            (Some(o), Some(n)) => format!("{:>w$} {:>w$}", o, n, w = ln_w),
                            (Some(o), None) => format!("{:>w$} {:>w$}", o, "", w = ln_w),
                            (None, Some(n)) => format!("{:>w$} {:>w$}", "", n, w = ln_w),
                            (None, None) => format!("{:>w$} {:>w$}", "", "", w = ln_w),
                        }
                    } else {
                        let ln = if aline.kind == AnnotatedLineKind::Removed {
                            old.or(new)
                        } else {
                            new.or(old)
                        };
                        match ln {
                            Some(n) => format!("{:>w$} ", n, w = ln_w),
                            None => " ".repeat(ln_w + 1),
                        }
                    }
                };
                let ln_text = if wrap_offset > 0 {
                    let w = (ln_col_width as usize).saturating_sub(1);
                    if w > 0 {
                        format!("{:>w$} ", "↪")
                    } else {
                        "↪".to_string()
                    }
                } else if aline.is_moved {
                    if let Some(partner) = moved_code.partner(file_index, aline.diff_idx) {
                        let ln_total = ln_col_width as usize;
                        if let Some(marker) = moved_line_no_marker(file_index, aline.kind, partner)
                        {
                            format!("{marker:>w$} ", w = ln_total.saturating_sub(1))
                        } else {
                            format_ln(aline.old_line, aline.new_line)
                        }
                    } else {
                        format_ln(aline.old_line, aline.new_line)
                    }
                } else {
                    format_ln(aline.old_line, aline.new_line)
                };
                let ln_bg = match (aline.kind, aline.is_moved) {
                    (AnnotatedLineKind::Added, true) => Some(bg_moved_added()),
                    (AnnotatedLineKind::Added, false) => Some(bg_added()),
                    (AnnotatedLineKind::Removed, true) => Some(bg_moved_removed()),
                    (AnnotatedLineKind::Removed, false) => Some(bg_removed()),
                    _ => None,
                };
                let gutter_bg = match (aline.kind, aline.is_moved) {
                    (AnnotatedLineKind::Added, true) => Some(bg_gutter_moved_added()),
                    (AnnotatedLineKind::Added, false) => Some(bg_gutter_added()),
                    (AnnotatedLineKind::Removed, true) => Some(bg_gutter_moved_removed()),
                    (AnnotatedLineKind::Removed, false) => Some(bg_gutter_removed()),
                    _ => None,
                };
                let has_hidden_comment =
                    hidden_comment_lines
                        .as_ref()
                        .is_some_and(|(old_set, new_set)| match aline.kind {
                            AnnotatedLineKind::Added => {
                                aline.new_line.is_some_and(|l| new_set.contains(&l))
                            }
                            AnnotatedLineKind::Removed => {
                                aline.old_line.is_some_and(|l| old_set.contains(&l))
                            }
                            _ => {
                                aline.old_line.is_some_and(|l| old_set.contains(&l))
                                    || aline.new_line.is_some_and(|l| new_set.contains(&l))
                            }
                        });
                let sel_bg = bg_range_selection();
                let ln_item_style = if is_selected {
                    Style::default().fg(fg_ln_cursor()).bg(sel_bg)
                } else if is_cursor {
                    let bg = gutter_bg.map(brighten_color).unwrap_or(cursor_bg());
                    Style::default().fg(fg_ln_cursor()).bg(bg)
                } else if let Some(bg) = gutter_bg {
                    Style::default().fg(crate::ui::theme::white()).bg(bg)
                } else if has_hidden_comment {
                    Style::default()
                        .fg(fg_hidden_comment())
                        .bg(bg_hidden_comment())
                } else {
                    ln_style
                };
                let mut ln_item = ListItem::new(Span::styled(ln_text, ln_item_style));
                if !is_selected && !is_cursor {
                    if has_hidden_comment && gutter_bg.is_none() {
                        ln_item = ln_item.style(Style::default().bg(bg_hidden_comment()));
                    } else if let Some(bg) = gutter_bg {
                        ln_item = ln_item.style(Style::default().bg(bg));
                    }
                }
                ln_items.push(ln_item);
                let imp = aline.importance;
                let is_critical = imp == crate::pipeline::types::LineImportance::Critical;
                let gutter_ch =
                    moved_gutter_char(&annotated.lines, line_idx, moved_code, file_index);
                let sign_ch = if wrap_offset > 0 {
                    " "
                } else {
                    match aline.kind {
                        AnnotatedLineKind::Added => "+",
                        AnnotatedLineKind::Removed => "-",
                        _ => " ",
                    }
                };
                let gutter_color = match (aline.kind, aline.is_moved, is_critical) {
                    (AnnotatedLineKind::Added, true, _) => Some(GutterCell {
                        fg: crate::ui::theme::blue(),
                        bg: bg_gutter_moved_added(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_moved_added()),
                    }),
                    (AnnotatedLineKind::Added, false, true) => Some(GutterCell {
                        fg: fg_gutter_added_critical(),
                        bg: bg_gutter_added_critical(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_added_critical()),
                    }),
                    (AnnotatedLineKind::Added, false, false) => Some(GutterCell {
                        fg: fg_gutter_added(),
                        bg: bg_gutter_added(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_added()),
                    }),
                    (AnnotatedLineKind::Removed, true, _) => Some(GutterCell {
                        fg: crate::ui::theme::magenta(),
                        bg: bg_gutter_moved_removed(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_moved_removed()),
                    }),
                    (AnnotatedLineKind::Removed, false, true) => Some(GutterCell {
                        fg: fg_gutter_removed_critical(),
                        bg: bg_gutter_removed_critical(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_removed_critical()),
                    }),
                    (AnnotatedLineKind::Removed, false, false) => Some(GutterCell {
                        fg: fg_gutter_removed(),
                        bg: bg_gutter_removed(),
                        bar: gutter_ch,
                        sign: sign_ch,
                        sign_bg: Some(bg_gutter_removed()),
                    }),
                    _ => None,
                };
                while gutter_colors.len() + 1 < ln_items.len() {
                    gutter_colors.push(None);
                }
                gutter_colors.push(gutter_color);

                if cached_wrapped_diff_line
                    .as_ref()
                    .is_none_or(|(cached_idx, _, _, _)| *cached_idx != line_idx)
                {
                    let precomputed = file_highlights.get(line_idx).map(|v| v.as_slice());
                    let show_ws = show_whitespace;
                    let dl = if show_ws && precomputed.is_none() {
                        let vis = visualize_whitespace(&aline.content);
                        match aline.kind {
                            AnnotatedLineKind::Context => DiffLine::Context(vis),
                            AnnotatedLineKind::Added => DiffLine::Added(vis),
                            AnnotatedLineKind::Removed => DiffLine::Removed(vis),
                            _ => aline.to_diff_line(),
                        }
                    } else {
                        aline.to_diff_line()
                    };
                    let diff_line = diff_line_to_line(
                        &dl,
                        aline.paired_content.as_deref(),
                        syntax,
                        syntax_context,
                        aline.is_moved,
                        aline.importance < crate::pipeline::types::LineImportance::Medium,
                        aline.is_reformat_significant,
                        precomputed,
                        show_ws,
                    );
                    let diff_line = if code_wrap_width.is_none()
                        && let Some(limit) = line_length_indicator
                    {
                        append_line_length_marker(diff_line, &aline.content, limit)
                    } else {
                        diff_line
                    };
                    let (diff_line, is_match, is_focused_match) = if has_search {
                        if contains_case_insensitive_lower(&aline.content, &diff_query) {
                            let match_idx = if wrap_offset == 0 {
                                let idx = running_match_idx;
                                running_match_idx += 1;
                                idx
                            } else {
                                running_match_idx.saturating_sub(1)
                            };
                            let focused_match = focus_match_idx == Some(match_idx);
                            (
                                highlight_search_in_line(diff_line, &diff_query, focused_match),
                                true,
                                focused_match,
                            )
                        } else {
                            (diff_line, false, false)
                        }
                    } else {
                        (diff_line, false, false)
                    };
                    let wrapped = match code_wrap_width {
                        Some(width) => wrap_styled_code_line(diff_line, width),
                        None => {
                            let (clipped, overflow) =
                                clip_line_horizontal(diff_line, h_scroll, code_col_width);
                            any_right_overflow |= overflow;
                            vec![clipped]
                        }
                    };
                    cached_wrapped_diff_line =
                        Some((line_idx, wrapped, is_match, is_focused_match));
                }
                let (_, ref wrapped_lines, is_match, is_focused_match) =
                    *cached_wrapped_diff_line.as_ref().unwrap();
                let diff_line = wrapped_lines.get(wrap_offset).cloned().unwrap_or_default();
                let diff_line = if is_selected {
                    selection_highlight_line(diff_line, sel_bg)
                } else if is_cursor {
                    cursor_highlight_line(diff_line)
                } else {
                    diff_line
                };
                let mut item = ListItem::new(diff_line);
                if is_selected {
                    item = item.style(Style::default().bg(sel_bg));
                } else if is_match {
                    let bg = if is_focused_match {
                        crate::ui::theme::search_match_focused_bg()
                    } else {
                        crate::ui::theme::search_match_bg()
                    };
                    let bg = if is_cursor { brighten_color(bg) } else { bg };
                    item = item.style(Style::default().bg(bg));
                } else if is_cursor {
                    let bg = match ln_bg {
                        Some(color) => brighten_color(color),
                        None => cursor_bg(),
                    };
                    item = item.style(Style::default().bg(bg));
                } else if let Some(bg) = ln_bg {
                    item = item.style(Style::default().bg(bg));
                }
                if is_cursor || is_selected {
                    cursor_handled = true;
                }
                items.push(item);
            }
            UnifiedRow::CiAnnotation { line_idx, ann_idx } => {
                let ann = &annotated.lines[*line_idx].ci_annotations[*ann_idx];
                ln_items.push(ln_empty_item.clone());
                items.push(ci_annotation_item(ann));
            }
            UnifiedRow::LineComment { thread_idx, offset } => {
                if cached_comment_items
                    .as_ref()
                    .is_none_or(|(ti, _)| *ti != *thread_idx)
                {
                    let rendered = comment_items(
                        &threads_slice[*thread_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_comment_items = Some((*thread_idx, rendered));
                }
                let ci = cached_comment_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                ln_items.push(ln_empty_item.clone());
                items.push(ci);
            }
            UnifiedRow::LinePending {
                pending_idx,
                offset,
            } => {
                if cached_pending_items
                    .as_ref()
                    .is_none_or(|(pi, _)| *pi != *pending_idx)
                {
                    let rendered = pending_comment_items(
                        &pending_slice[*pending_idx],
                        comments_version,
                        syntax_ctx,
                        comment_wrap_width,
                    );
                    cached_pending_items = Some((*pending_idx, rendered));
                }
                let pi_item = cached_pending_items
                    .as_ref()
                    .and_then(|(_, list)| list.get(*offset))
                    .cloned()
                    .unwrap_or_else(|| ListItem::new(Line::default()));
                ln_items.push(ln_empty_item.clone());
                items.push(pi_item);
            }
            UnifiedRow::Truncated => {
                ln_items.push(ListItem::new(Span::raw("")));
                items.push(ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(
                            "  {} Diff truncated by GitHub — press ",
                            crate::ui::icons::warning_symbol()
                        ),
                        Style::default().fg(crate::ui::theme::yellow()),
                    ),
                    Span::styled(
                        "Ctrl-l",
                        Style::default()
                            .fg(crate::ui::theme::yellow())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        " to load full diff",
                        Style::default().fg(crate::ui::theme::yellow()),
                    ),
                ])));
            }
        }
    }

    if let Some(UnifiedRow::HunkHeader { line_idx, .. }) = rows.get(cursor) {
        fold_anchor_cursor_map.entry(cursor).or_insert((
            annotated.lines[*line_idx].diff_idx,
            cursor.saturating_sub(pre_scroll),
        ));
    }

    let search_label = if has_search {
        Some(if let Some(idx) = focus_match_idx {
            format!("({}/{total_match_count} matches)", idx + 1)
        } else {
            format!("({total_match_count} matches)")
        })
    } else {
        None
    };
    let title_path = display_file_path(file, false);
    let unresolved_comments = unresolved_comment_count_for_file(
        diff_comments,
        &file.path,
        file.previous_path.as_deref(),
        hide_resolved_comments,
    );
    let ci_annotations =
        ci_annotation_count_for_file(ci_annotation_map, &file.path, file.previous_path.as_deref());
    let title_line = diff_file_title_line(
        DiffFileTitleMeta {
            path: &title_path,
            viewed: file.viewed,
            added: file.added,
            removed: file.removed,
            status: &file.status,
            unresolved_comments,
            ci_annotations,
            search_label: search_label.as_deref(),
        },
        area.width.saturating_sub(2) as usize,
    );
    let content_area = ReviewPanel {
        title: None,
        footer: None,
        border_style,
        header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
        subheader: subheader.map(|line| (line, Style::default())),
        search: diff_search_active.then_some(search_line),
    }
    .render(frame, area)
    .content;

    let cols = Layout::horizontal([
        Constraint::Length(gutter_width),
        Constraint::Length(1), // gap between gutter and line numbers
        Constraint::Length(ln_col_width),
        Constraint::Min(0),
    ])
    .split(content_area);
    let gutter_area = cols[0];
    let ln_area = cols[2];
    let code_area = cols[3];

    // Fallback cursor highlight for comment/pending items
    if focused && !cursor_handled && cursor >= pre_scroll && cursor < vis_end {
        let vec_idx = cursor - pre_scroll;
        if vec_idx < items.len() {
            let item = items.remove(vec_idx);
            items.insert(vec_idx, item.style(Style::default().bg(cursor_bg())));
            let ln_item = ln_items.remove(vec_idx);
            ln_items.insert(vec_idx, ln_item.style(Style::default().bg(cursor_bg())));
        }
    }

    // Build gutter bar items (pad with None to match ln_items length)
    while gutter_colors.len() < ln_items.len() {
        gutter_colors.push(None);
    }
    let gutter_items: Vec<ListItem> = gutter_colors
        .iter()
        .enumerate()
        .map(|(vis_offset, color)| {
            let row_idx = pre_scroll + vis_offset;
            let row_cursor = focused && row_idx == cursor;
            let row_selected = sel_range.is_some_and(|(s, e)| row_idx >= s && row_idx <= e);
            match color {
                Some(cell) if row_selected => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(bg_range_selection()),
                )),
                Some(cell) if row_cursor => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(if cell.bar == " " {
                        cursor_bg()
                    } else {
                        brighten_color(cell.bg)
                    }),
                )),
                Some(cell) => ListItem::new(Span::styled(
                    cell.bar,
                    Style::default().fg(cell.fg).bg(cell.bg),
                )),
                None if row_selected => {
                    ListItem::new(Span::styled(" ", Style::default().bg(bg_range_selection())))
                }
                None if row_cursor => {
                    ListItem::new(Span::styled(" ", Style::default().bg(cursor_bg())))
                }
                None => ListItem::new(Span::raw(" ")),
            }
        })
        .collect();
    let gap_items: Vec<ListItem> = gutter_colors
        .iter()
        .enumerate()
        .map(|(vis_offset, color)| {
            let row_idx = pre_scroll + vis_offset;
            let row_cursor = focused && row_idx == cursor;
            let row_selected = sel_range.is_some_and(|(s, e)| row_idx >= s && row_idx <= e);
            match color {
                Some(cell) if row_selected => ListItem::new(Span::styled(
                    cell.sign,
                    Style::default().fg(cell.fg).bg(bg_range_selection()),
                )),
                Some(cell) if row_cursor => {
                    let bg = match cell.sign_bg {
                        Some(bg) if cell.sign != " " => brighten_color(bg),
                        _ => cursor_bg(),
                    };
                    ListItem::new(Span::styled(cell.sign, Style::default().fg(cell.fg).bg(bg)))
                }
                Some(cell) => match cell.sign_bg {
                    Some(bg) => {
                        ListItem::new(Span::styled(cell.sign, Style::default().fg(cell.fg).bg(bg)))
                    }
                    None => ListItem::new(Span::raw(cell.sign)),
                },
                None if row_selected => {
                    ListItem::new(Span::styled(" ", Style::default().bg(bg_range_selection())))
                }
                None if row_cursor => {
                    ListItem::new(Span::styled(" ", Style::default().bg(cursor_bg())))
                }
                None => ListItem::new(Span::raw(" ")),
            }
        })
        .collect();

    frame.render_widget(List::new(gutter_items), gutter_area);
    frame.render_widget(List::new(gap_items), cols[1]);
    frame.render_widget(List::new(ln_items), ln_area);
    frame.render_widget(List::new(items), code_area);

    crate::ui::scrollbar::render_diff_overview_scrollbar(
        frame,
        area,
        total_items,
        content_area.height as usize,
        pre_scroll,
        focused,
        &layout.overview_markers,
    );
    if code_wrap_width.is_none() {
        crate::ui::scrollbar::render_horizontal_scroll_indicators(
            frame,
            area,
            diff_h_scroll,
            any_right_overflow,
        );
    }

    let mut maps = layout.maps.clone();
    maps.fold_anchor = Arc::new(fold_anchor_cursor_map);

    // Sticky hunk header: overlay the function name across the full top row
    if let Some(header) = sticky_header
        && show_sticky_header
    {
        let display_name = sticky_breadcrumb.unwrap_or_else(|| hunk_func_name(header));
        if !display_name.is_empty() {
            let sticky_bg = crate::ui::theme::surface_sticky();
            let sticky_area = ratatui::layout::Rect {
                x: content_area.x,
                y: content_area.y,
                width: content_area.width,
                height: 1,
            };
            let sticky_line = Line::from(vec![
                Span::styled(
                    " ↳ ",
                    Style::default().fg(crate::ui::theme::cyan()).bg(sticky_bg),
                ),
                Span::styled(
                    display_name.to_string(),
                    Style::default()
                        .fg(fg_hunk_func())
                        .bg(sticky_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(sticky_line).style(Style::default().bg(sticky_bg)),
                sticky_area,
            );
        }
    }
    (maps, total_items)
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
