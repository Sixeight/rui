use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use syntect::{highlighting::Theme, parsing::SyntaxSet};

use crate::app::App;
use crate::moved::MovedCodeMap;
use crate::pipeline::density::{
    density_change_summary, density_noise_runs, density_placeholder_label,
};
use crate::pipeline::preprocess::preprocess_hunks;
use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind, LineImportance};
use crate::types::{
    CommentTarget, CommentThread, DensityMode, DiffFile, DiffFocus, PendingReviewComment,
    format_datetime,
};
use crate::types::{ContextExpandTarget, below_context_window, expanded_context_window};

use super::diff_cursor_maps::{DiffCursorMaps, FoldPreviewTarget, MovedJumpTarget};
use super::helpers::{
    DiffFileTitleMeta, app_diff_context_bar, ci_annotation_count_for_file, clip_line_horizontal,
    contains_case_insensitive_lower, cursor_highlight_line, diff_file_title_line, diff_search_line,
    display_file_path, fold_placeholder_gutter, highlight_search_in_line, hunk_review_hint_label,
    moved_block_label, moved_block_marker, moved_line_no_marker, reaction_summary_spans,
    selection_highlight_line, unresolved_comment_count_for_file, wrap_line,
};
use super::markdown::cached_markdown_to_lines;
use super::syntax::{
    append_line_length_marker, bg_added, bg_comment_card, bg_diff_file_header, bg_empty, bg_fold,
    bg_hunk_header, bg_moved_added, bg_moved_removed, bg_pending, bg_range_selection, bg_removed,
    brighten_color, cursor_bg, fg_comment_bar, fg_comment_body, fg_comment_border,
    fg_comment_header, fg_hunk_sep, fg_line_number, fg_panel_separator, fg_pending_bar,
    fg_pending_body, fg_pending_border, fg_pending_header, find_syntax,
    precompute_file_highlights_with_source, review_border, side_cell_to_line,
};
use super::unified::{
    adaptive_hidden_runs_for_rendering, record_hunk_body_expand_targets, remaining_hidden_gap,
    wrap_styled_code_line, wrapped_code_row_count,
};

#[derive(Clone)]
pub(super) enum SideCell {
    Empty,
    Context(String),
    ExpandedContext(String),
    Removed(String, Option<String>),
    Added(String, Option<String>),
    Header(String),
    /// Collapsed density / indent / adaptive fold placeholder.
    Fold(String),
    HunkHeader(String, Option<String>, Option<&'static str>, Option<usize>),
    CommentLine(Line<'static>, Option<Color>),
}

#[derive(Clone)]
pub(super) struct SideBySideRow {
    pub(super) left: SideCell,
    pub(super) right: SideCell,
    pub(super) left_line_no: Option<u64>,
    pub(super) right_line_no: Option<u64>,
    pub(super) left_diff_idx: Option<usize>,
    pub(super) right_diff_idx: Option<usize>,
    pub(super) left_importance: LineImportance,
    pub(super) right_importance: LineImportance,
    pub(super) left_reformat_significant: bool,
    pub(super) right_reformat_significant: bool,
    pub(super) wrap_offset: usize,
}

fn side_code_column_width(panel_width: u16, max_line: u64) -> usize {
    let inner_w = panel_width.saturating_sub(2);
    let half_w = inner_w.saturating_sub(1) / 2;
    let ln_w = if max_line == 0 {
        0
    } else {
        (max_line.to_string().len() + 1) as u16
    };
    let prefix = if ln_w > 0 { 2 + ln_w } else { 1 };
    (half_w.saturating_sub(prefix) as usize).max(1)
}

fn side_code_wrap_width(panel_width: u16, max_line: u64, wrap_lines: bool) -> Option<usize> {
    wrap_lines.then(|| side_code_column_width(panel_width, max_line))
}

struct SideLayoutSource<T> {
    value: Arc<T>,
    width: u16,
}

impl<T> SideLayoutSource<T> {
    fn new(value: Arc<T>, width: u16) -> Self {
        Self { value, width }
    }

    fn matches(&self, value: &Arc<T>, width: u16) -> bool {
        self.width == width && Arc::ptr_eq(&self.value, value)
    }
}

type OverviewMarkers = Arc<Vec<(usize, crate::ui::scrollbar::OverviewMark)>>;

struct SideLayoutCache {
    source: SideLayoutSource<AnnotatedDiff>,
    breadcrumbs: Arc<Vec<Option<String>>>,
    code_wrap_width: Option<usize>,
    rows: Arc<Vec<SideBySideRow>>,
    maps: DiffCursorMaps,
    diff_idx_map: Arc<HashMap<usize, usize>>,
    overview_markers: OverviewMarkers,
    hunk_header_rows: Arc<Vec<usize>>,
}

type CachedSideLayout = (
    Arc<Vec<SideBySideRow>>,
    DiffCursorMaps,
    Arc<HashMap<usize, usize>>,
    OverviewMarkers,
    Arc<Vec<usize>>,
);

thread_local! {
    static SIDE_LAYOUT_CACHE: RefCell<Option<SideLayoutCache>> = const { RefCell::new(None) };
}

fn cached_side_layout(
    annotated: &Arc<AnnotatedDiff>,
    breadcrumbs: &Arc<Vec<Option<String>>>,
    width: u16,
    code_wrap_width: Option<usize>,
) -> Option<CachedSideLayout> {
    SIDE_LAYOUT_CACHE.with(|cache| {
        let cache = cache.borrow();
        let cache = cache.as_ref()?;
        if cache.source.matches(annotated, width)
            && Arc::ptr_eq(&cache.breadcrumbs, breadcrumbs)
            && cache.code_wrap_width == code_wrap_width
        {
            Some((
                Arc::clone(&cache.rows),
                cache.maps.clone(),
                Arc::clone(&cache.diff_idx_map),
                Arc::clone(&cache.overview_markers),
                Arc::clone(&cache.hunk_header_rows),
            ))
        } else {
            None
        }
    })
}

fn build_side_layout_indices(
    rows: &[SideBySideRow],
) -> (Vec<(usize, crate::ui::scrollbar::OverviewMark)>, Vec<usize>) {
    let mut overview_markers = Vec::new();
    let mut hunk_header_rows = Vec::new();
    for (row_idx, row) in rows.iter().enumerate() {
        if matches!(&row.left, SideCell::HunkHeader(_, _, _, _)) {
            hunk_header_rows.push(row_idx);
        }
        if matches!(row.left, SideCell::CommentLine(_, _))
            || matches!(row.right, SideCell::CommentLine(_, _))
        {
            overview_markers.push((row_idx, crate::ui::scrollbar::OverviewMark::Comment));
        } else if matches!(row.left, SideCell::Removed(_, _)) {
            overview_markers.push((row_idx, crate::ui::scrollbar::OverviewMark::Removed));
        } else if matches!(row.right, SideCell::Added(_, _)) {
            overview_markers.push((row_idx, crate::ui::scrollbar::OverviewMark::Added));
        }
    }
    (overview_markers, hunk_header_rows)
}

fn store_side_layout(
    annotated: Arc<AnnotatedDiff>,
    breadcrumbs: Arc<Vec<Option<String>>>,
    width: u16,
    code_wrap_width: Option<usize>,
    rows: Arc<Vec<SideBySideRow>>,
    maps: DiffCursorMaps,
    diff_idx_map: Arc<HashMap<usize, usize>>,
) -> (OverviewMarkers, Arc<Vec<usize>>) {
    let (overview_markers, hunk_header_rows) = build_side_layout_indices(&rows);
    let overview_markers = Arc::new(overview_markers);
    let hunk_header_rows = Arc::new(hunk_header_rows);
    SIDE_LAYOUT_CACHE.with(|cache| {
        *cache.borrow_mut() = Some(SideLayoutCache {
            source: SideLayoutSource::new(annotated, width),
            breadcrumbs,
            code_wrap_width,
            rows,
            maps,
            diff_idx_map,
            overview_markers: Arc::clone(&overview_markers),
            hunk_header_rows: Arc::clone(&hunk_header_rows),
        });
    });
    (overview_markers, hunk_header_rows)
}

fn side_hunk_header_display_name(row: &SideBySideRow) -> Option<&str> {
    match &row.left {
        SideCell::HunkHeader(header, breadcrumb, _, _) => breadcrumb
            .as_deref()
            .or_else(|| Some(super::helpers::hunk_func_name(header)))
            .filter(|name| !name.is_empty()),
        _ => None,
    }
}

fn sticky_hunk_header_indexed<'a>(
    rows: &'a [SideBySideRow],
    hunk_header_rows: &[usize],
    scroll: usize,
) -> Option<&'a str> {
    let limit = scroll.min(rows.len());
    let pos = hunk_header_rows.partition_point(|&row_idx| row_idx < limit);
    for &row_idx in hunk_header_rows[..pos].iter().rev() {
        if let Some(name) = side_hunk_header_display_name(&rows[row_idx]) {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
fn sticky_hunk_header(rows: &[SideBySideRow], scroll: usize) -> Option<&str> {
    let (_, hunk_header_rows) = build_side_layout_indices(rows);
    sticky_hunk_header_indexed(rows, &hunk_header_rows, scroll)
}

fn cluster_header_row(summary: &str) -> SideBySideRow {
    SideBySideRow {
        left: SideCell::Header(summary.to_string()),
        right: SideCell::Header(summary.to_string()),
        left_line_no: None,
        right_line_no: None,
        left_diff_idx: None,
        right_diff_idx: None,
        left_importance: LineImportance::High,
        right_importance: LineImportance::High,
        left_reformat_significant: false,
        right_reformat_significant: false,
        wrap_offset: 0,
    }
}

fn side_cell_content(cell: &SideCell) -> Option<&str> {
    match cell {
        SideCell::Context(s)
        | SideCell::ExpandedContext(s)
        | SideCell::Removed(s, _)
        | SideCell::Added(s, _) => Some(s),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_moved_block_header(
    rows: &mut Vec<SideBySideRow>,
    row_count: &mut usize,
    moved_targets: &mut Vec<Option<MovedJumpTarget>>,
    vis_start: usize,
    vis_end: usize,
    moved_code: &MovedCodeMap,
    files: &[DiffFile],
    file_index: usize,
    file_path: &str,
    diff_idx: usize,
    kind: AnnotatedLineKind,
) {
    if let Some(block) = moved_code.block(file_index, diff_idx) {
        while moved_targets.len() <= *row_count {
            moved_targets.push(None);
        }
        if let Some(partner) = moved_code.partner(file_index, diff_idx) {
            moved_targets[*row_count] = Some(MovedJumpTarget {
                file_index: partner.partner_file_index,
                diff_idx: partner.partner_diff_idx,
            });
        }
        if *row_count >= vis_start && *row_count < vis_end {
            let partner_path = &files[block.partner_file_index].path;
            let label = moved_block_label(kind, file_path, partner_path, block);
            rows.push(SideBySideRow {
                left: SideCell::Header(format!(" {label}")),
                right: SideCell::Header(format!(" {label}")),
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::Low,
                right_importance: LineImportance::Low,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            });
        }
        *row_count += 1;
    }
}

pub(super) fn side_cell_bg(cell: &SideCell, is_moved: bool) -> Option<Color> {
    match cell {
        SideCell::Added(_, _) => Some(if is_moved {
            bg_moved_added()
        } else {
            bg_added()
        }),
        SideCell::Removed(_, _) => Some(if is_moved {
            bg_moved_removed()
        } else {
            bg_removed()
        }),
        SideCell::Empty => Some(bg_empty()),
        SideCell::Context(_) => None,
        SideCell::ExpandedContext(_) => Some(crate::ui::theme::expanded_context_bg()),
        SideCell::Fold(_) => Some(bg_fold()),
        SideCell::HunkHeader(_, _, _, _) => Some(bg_hunk_header()),
        SideCell::CommentLine(_, bg) => *bg,
        SideCell::Header(_) => None,
    }
}

fn side_cell_gutter_colors(
    cell: &SideCell,
    is_moved: bool,
    importance: LineImportance,
    moved_marker: Option<&'static str>,
) -> Option<(Color, Color, &'static str)> {
    use super::syntax::{
        bg_gutter_added, bg_gutter_added_critical, bg_gutter_moved_added, bg_gutter_moved_removed,
        bg_gutter_removed, bg_gutter_removed_critical, fg_gutter_added, fg_gutter_added_critical,
        fg_gutter_removed, fg_gutter_removed_critical, gutter_char_for_importance,
    };
    let ch = moved_marker.unwrap_or_else(|| gutter_char_for_importance(importance));
    let is_critical = importance == LineImportance::Critical;
    match cell {
        SideCell::Added(_, _) => Some(if is_moved {
            (crate::ui::theme::blue(), bg_gutter_moved_added(), ch)
        } else if is_critical {
            (fg_gutter_added_critical(), bg_gutter_added_critical(), ch)
        } else {
            (fg_gutter_added(), bg_gutter_added(), ch)
        }),
        SideCell::Removed(_, _) => Some(if is_moved {
            (crate::ui::theme::magenta(), bg_gutter_moved_removed(), ch)
        } else if is_critical {
            (
                fg_gutter_removed_critical(),
                bg_gutter_removed_critical(),
                ch,
            )
        } else {
            (fg_gutter_removed(), bg_gutter_removed(), ch)
        }),
        _ => None,
    }
}

fn signal_density_fold_row(first: &AnnotatedLine, lines: &[AnnotatedLine]) -> SideBySideRow {
    let label = format!(" ⋯ {} · low-signal ⋯", density_change_summary(lines));
    SideBySideRow {
        left: SideCell::Fold(label.clone()),
        right: SideCell::Fold(label),
        left_line_no: None,
        right_line_no: None,
        left_diff_idx: Some(first.diff_idx),
        right_diff_idx: None,
        left_importance: LineImportance::Low,
        right_importance: LineImportance::Low,
        left_reformat_significant: false,
        right_reformat_significant: false,
        wrap_offset: 0,
    }
}

fn moved_row_marker(
    rows: &[SideBySideRow],
    row_idx: usize,
    diff_idx: usize,
    line_no: Option<u64>,
    moved_pair: &crate::moved::MovedPair,
    is_right: bool,
) -> &'static str {
    let is_connected = |other: &SideBySideRow, delta: i64| {
        let other_diff_idx = if is_right {
            other.right_diff_idx
        } else {
            other.left_diff_idx
        };
        let other_line_no = if is_right {
            other.right_line_no
        } else {
            other.left_line_no
        };
        match (other_diff_idx, other_line_no) {
            (Some(other_diff_idx), Some(other_line_no)) => {
                let current_diff_idx = diff_idx as i64;
                let other_diff_idx = other_diff_idx as i64;
                let current_line_no = line_no.unwrap_or(0) as i64;
                other_diff_idx - current_diff_idx == delta
                    && other_line_no as i64 - current_line_no == delta
            }
            _ => false,
        }
    };

    let continues_from_prev = row_idx
        .checked_sub(1)
        .and_then(|idx| rows.get(idx))
        .is_some_and(|prev| is_connected(prev, -1));
    let continues_to_next = rows
        .get(row_idx + 1)
        .is_some_and(|next| is_connected(next, 1));

    if moved_pair.partner_line == 0 {
        return moved_block_marker(false, false);
    }
    moved_block_marker(!continues_from_prev, !continues_to_next)
}

pub(super) fn side_cell_matches(cell: &SideCell, query_lower: &str) -> bool {
    let text = match cell {
        SideCell::Context(s)
        | SideCell::ExpandedContext(s)
        | SideCell::Removed(s, _)
        | SideCell::Added(s, _)
        | SideCell::Header(s)
        | SideCell::Fold(s)
        | SideCell::HunkHeader(s, _, _, _) => s,
        SideCell::Empty | SideCell::CommentLine(_, _) => return false,
    };
    contains_case_insensitive_lower(text, query_lower)
}

pub(super) fn is_left_diff_match(cell: &SideCell, query_lower: &str) -> bool {
    match cell {
        SideCell::Removed(s, _)
        | SideCell::Context(s)
        | SideCell::ExpandedContext(s)
        | SideCell::Header(s)
        | SideCell::Fold(s) => contains_case_insensitive_lower(s, query_lower),
        _ => false,
    }
}

pub(super) fn is_right_diff_match(cell: &SideCell, query_lower: &str) -> bool {
    match cell {
        SideCell::Added(s, _) => contains_case_insensitive_lower(s, query_lower),
        _ => false,
    }
}

fn comment_side_rows(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let card_bg = bg_comment_card();
    let border_style = Style::default().fg(fg_comment_border()).bg(card_bg);
    let bar_style = Style::default().fg(fg_comment_bar()).bg(card_bg);
    let on_right = thread.side == "RIGHT";

    let make_row = |content: SideCell, empty: SideCell| -> SideBySideRow {
        if on_right {
            SideBySideRow {
                left: empty,
                right: content,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        } else {
            SideBySideRow {
                left: content,
                right: empty,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        }
    };

    let empty_cell = || SideCell::CommentLine(Line::default(), None);
    let card_cell = |line: Line<'static>| SideCell::CommentLine(line, Some(card_bg));
    let styled_cell = |text: String, style: Style| card_cell(Line::from(Span::styled(text, style)));

    // Top border
    rows.push(make_row(
        styled_cell("╭───".to_string(), border_style),
        empty_cell(),
    ));

    for (ci, comment) in thread.comments.iter().enumerate() {
        if ci > 0 {
            rows.push(make_row(
                styled_cell("│ ".to_string(), bar_style),
                empty_cell(),
            ));
        }
        let indent = if ci > 0 { "  " } else { "" };
        let header = Line::from(vec![
            Span::styled("│ ", bar_style),
            Span::styled(
                format!("{indent}@{}", comment.author),
                Style::default()
                    .fg(fg_comment_header())
                    .bg(card_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", format_datetime(&comment.created_at)),
                Style::default()
                    .fg(crate::ui::theme::dark_gray())
                    .bg(card_bg),
            ),
        ]);
        rows.push(make_row(card_cell(header), empty_cell()));
        let bar_prefix = if ci > 0 { "│   " } else { "│ " };
        let bar_width = if ci > 0 { 4 } else { 2 };
        let body_width = wrap_width.saturating_sub(bar_width);
        for md_line in cached_markdown_to_lines(
            &comment.body,
            fg_comment_body(),
            Some(card_bg),
            comments_version,
            syntax_ctx,
        ) {
            for wrapped in wrap_line(md_line, body_width) {
                let mut spans = vec![Span::styled(bar_prefix, bar_style)];
                spans.extend(wrapped.spans);
                rows.push(make_row(card_cell(Line::from(spans)), empty_cell()));
            }
        }
        if let Some(reactions) = reaction_summary_spans(&comment.reactions) {
            rows.push(make_row(
                styled_cell(format!("{bar_prefix} "), bar_style),
                empty_cell(),
            ));
            rows.push(make_row(card_cell(Line::from(reactions)), empty_cell()));
        }
    }

    // Bottom border
    rows.push(make_row(
        styled_cell("╰───".to_string(), border_style),
        empty_cell(),
    ));

    rows
}

fn comment_side_thread_targets(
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
            Some(bg_comment_card()),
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
fn comment_side_reaction_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<Option<crate::types::ReactionTarget>> {
    comment_side_thread_targets(thread, comments_version, syntax_ctx, wrap_width).1
}

#[cfg(test)]
fn comment_side_reply_targets(
    thread: &CommentThread,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<CommentTarget> {
    comment_side_thread_targets(thread, comments_version, syntax_ctx, wrap_width).0
}

fn pending_comment_side_rows(
    comment: &PendingReviewComment,
    comments_version: usize,
    syntax_ctx: Option<(&SyntaxSet, &Theme)>,
    wrap_width: usize,
) -> Vec<SideBySideRow> {
    let mut rows = Vec::new();
    let pending_bg = bg_pending();
    let border_style = Style::default().fg(fg_pending_border()).bg(pending_bg);
    let bar_style = Style::default().fg(fg_pending_bar()).bg(pending_bg);
    let on_right = comment.side == "RIGHT";

    let make_row = |content: SideCell, empty: SideCell| -> SideBySideRow {
        if on_right {
            SideBySideRow {
                left: empty,
                right: content,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        } else {
            SideBySideRow {
                left: content,
                right: empty,
                left_line_no: None,
                right_line_no: None,
                left_diff_idx: None,
                right_diff_idx: None,
                left_importance: LineImportance::High,
                right_importance: LineImportance::High,
                left_reformat_significant: false,
                right_reformat_significant: false,
                wrap_offset: 0,
            }
        }
    };

    let empty_cell = || SideCell::CommentLine(Line::default(), None);
    let pending_cell = |line: Line<'static>| SideCell::CommentLine(line, Some(pending_bg));
    let styled_cell =
        |text: String, style: Style| pending_cell(Line::from(Span::styled(text, style)));

    rows.push(make_row(
        styled_cell("╭── pending".to_string(), border_style),
        empty_cell(),
    ));

    let header = Line::from(vec![
        Span::styled("│ ", bar_style),
        Span::styled(
            format!(
                "{} You (pending)",
                crate::ui::icons::pending_comment_symbol()
            ),
            Style::default()
                .fg(fg_pending_header())
                .bg(pending_bg)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    rows.push(make_row(pending_cell(header), empty_cell()));

    let body_width = wrap_width.saturating_sub(2);
    for md_line in cached_markdown_to_lines(
        &comment.body,
        fg_pending_body(),
        Some(pending_bg),
        comments_version,
        syntax_ctx,
    ) {
        for wrapped in wrap_line(md_line, body_width) {
            let mut spans = vec![Span::styled("│ ", bar_style)];
            spans.extend(wrapped.spans);
            rows.push(make_row(pending_cell(Line::from(spans)), empty_cell()));
        }
    }

    rows.push(make_row(
        styled_cell("╰─────".to_string(), border_style),
        empty_cell(),
    ));

    rows
}

fn side_comment_row_count(
    thread: &CommentThread,
    comments_version: usize,
    wrap_width: usize,
) -> usize {
    comment_side_rows(thread, comments_version, None, wrap_width).len()
}

fn side_pending_row_count(
    comment: &PendingReviewComment,
    comments_version: usize,
    wrap_width: usize,
) -> usize {
    pending_comment_side_rows(comment, comments_version, None, wrap_width).len()
}

/// Build a mapping from diff_idx to annotated line index.
fn build_diff_idx_map(annotated: &AnnotatedDiff) -> HashMap<usize, usize> {
    annotated
        .lines
        .iter()
        .enumerate()
        .map(|(i, al)| (al.diff_idx, i))
        .collect()
}

fn record_indent_fold(
    map: &mut std::collections::HashMap<usize, (usize, usize)>,
    cursor_row: usize,
    file_index: usize,
    block_start: usize,
) {
    map.insert(cursor_row, (file_index, block_start));
}

fn expanded_context_row(line: &str, old_line: usize, new_line: usize) -> SideBySideRow {
    let line = crate::types::replace_tabs(line);
    SideBySideRow {
        left: SideCell::ExpandedContext(line.clone()),
        right: SideCell::ExpandedContext(line),
        left_line_no: Some(old_line as u64),
        right_line_no: Some(new_line as u64),
        left_diff_idx: None,
        right_diff_idx: None,
        left_importance: LineImportance::High,
        right_importance: LineImportance::High,
        left_reformat_significant: false,
        right_reformat_significant: false,
        wrap_offset: 0,
    }
}

struct SideLayoutInput<'a> {
    files: &'a [DiffFile],
    file_index: usize,
    comments_version: usize,
    syntax_ctx: (&'a SyntaxSet, &'a Theme),
    ignore_whitespace: bool,
    expanded_ranges: &'a HashMap<(usize, ContextExpandTarget), Vec<String>>,
    adaptive_fold_expanded: &'a HashSet<(usize, usize)>,
    density_mode: DensityMode,
    density_fold_expanded: &'a HashSet<(usize, usize)>,
    indent_fold_expanded: &'a HashSet<(usize, usize)>,
    moved_code: &'a MovedCodeMap,
    comment_wrap_width: usize,
    code_wrap_width: Option<usize>,
}

fn build_side_by_side_layout(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    input: &SideLayoutInput<'_>,
    hunk_breadcrumbs: &[Option<String>],
) -> (Vec<SideBySideRow>, usize, DiffCursorMaps) {
    let mut rows = Vec::new();
    let mut row_count: usize = 0;
    let mut cursor_targets: Vec<CommentTarget> = Vec::new();
    let mut left_cursor_targets: Vec<CommentTarget> = Vec::new();
    let mut reaction_targets: Vec<Option<crate::types::ReactionTarget>> = Vec::new();
    let mut moved_targets: Vec<Option<MovedJumpTarget>> = Vec::new();
    let mut diff_line_cursor_map: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    let file_path = input
        .files
        .get(input.file_index)
        .map(|f| f.path.clone())
        .unwrap_or_default();
    let comments_version = input.comments_version;
    let syntax_ctx = Some(input.syntax_ctx);
    let comment_wrap_width = input.comment_wrap_width;

    // Helper to record comment/reaction targets for a comment thread span
    let record_thread_targets =
        |cursor_targets: &mut Vec<CommentTarget>,
         reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>,
         start_idx: usize,
         count: usize,
         thread: &CommentThread| {
            if let Some(first) = thread.comments.first() {
                let (thread_reply_targets, thread_reaction_targets) = comment_side_thread_targets(
                    thread,
                    comments_version,
                    syntax_ctx,
                    comment_wrap_width,
                );
                for idx in start_idx..start_idx + count {
                    if idx < cursor_targets.len() {
                        cursor_targets[idx] = thread_reply_targets
                            .get(idx - start_idx)
                            .cloned()
                            .unwrap_or(CommentTarget::Reply {
                                comment_id: first.id,
                            });
                        reaction_targets[idx] = thread_reaction_targets
                            .get(idx - start_idx)
                            .cloned()
                            .unwrap_or(Some(crate::types::ReactionTarget::ReviewComment(first.id)));
                    }
                }
            }
        };

    // File-level comments
    if let Some(thread_indices) = annotated.comment_map.get(&usize::MAX) {
        for &ti in thread_indices {
            let thread = &threads_slice[ti];
            let count = side_comment_row_count(thread, comments_version, comment_wrap_width);
            let start = row_count;
            let end = row_count + count;
            if end > vis_start && row_count < vis_end {
                for r in comment_side_rows(thread, comments_version, syntax_ctx, comment_wrap_width)
                {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(r);
                    }
                    row_count += 1;
                }
            } else {
                row_count += count;
            }
            // Ensure cursor_targets is large enough
            while cursor_targets.len() < row_count {
                cursor_targets.push(CommentTarget::None);
                reaction_targets.push(None);
            }
            record_thread_targets(
                &mut cursor_targets,
                &mut reaction_targets,
                start,
                count,
                thread,
            );
        }
    }
    if let Some(pending_indices) = annotated.pending_map.get(&usize::MAX) {
        for &pi in pending_indices {
            let pc = &pending_slice[pi];
            let count = side_pending_row_count(pc, comments_version, comment_wrap_width);
            let end = row_count + count;
            if end > vis_start && row_count < vis_end {
                for r in
                    pending_comment_side_rows(pc, comments_version, syntax_ctx, comment_wrap_width)
                {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(r);
                    }
                    row_count += 1;
                }
            } else {
                row_count += count;
            }
        }
    }

    // Helper closure to insert comments for a given diff_idx
    let insert_comments =
        |rows: &mut Vec<SideBySideRow>,
         row_count: &mut usize,
         diff_idx: usize,
         annotated: &AnnotatedDiff,
         threads_slice: &[CommentThread],
         pending_slice: &[PendingReviewComment],
         cursor_targets: &mut Vec<CommentTarget>,
         reaction_targets: &mut Vec<Option<crate::types::ReactionTarget>>| {
            if let Some(thread_indices) = annotated.comment_map.get(&diff_idx) {
                for &ti in thread_indices {
                    let thread = &threads_slice[ti];
                    let count =
                        side_comment_row_count(thread, comments_version, comment_wrap_width);
                    let start = *row_count;
                    let end = *row_count + count;
                    if end > vis_start && *row_count < vis_end {
                        for r in comment_side_rows(
                            thread,
                            comments_version,
                            syntax_ctx,
                            comment_wrap_width,
                        ) {
                            if *row_count >= vis_start && *row_count < vis_end {
                                rows.push(r);
                            }
                            *row_count += 1;
                        }
                    } else {
                        *row_count += count;
                    }
                    // Ensure cursor_targets is large enough
                    while cursor_targets.len() < *row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    record_thread_targets(cursor_targets, reaction_targets, start, count, thread);
                }
            }
            if let Some(pending_indices) = annotated.pending_map.get(&diff_idx) {
                for &pi in pending_indices {
                    let pc = &pending_slice[pi];
                    let count = side_pending_row_count(pc, comments_version, comment_wrap_width);
                    let end = *row_count + count;
                    if end > vis_start && *row_count < vis_end {
                        for r in pending_comment_side_rows(
                            pc,
                            comments_version,
                            syntax_ctx,
                            comment_wrap_width,
                        ) {
                            if *row_count >= vis_start && *row_count < vis_end {
                                rows.push(r);
                            }
                            *row_count += 1;
                        }
                    } else {
                        *row_count += count;
                    }
                }
            }
        };

    let file_index = input.file_index;
    let hunks = input
        .files
        .get(file_index)
        .map(|file| preprocess_hunks(&file.hunks, input.ignore_whitespace))
        .unwrap_or_default();
    let expanded = input.expanded_ranges;
    let hunk_review_hints: Vec<Option<&'static str>> = if input.ignore_whitespace {
        Vec::new()
    } else {
        input
            .files
            .get(file_index)
            .map(|file| file.hunks.iter().map(hunk_review_hint_label).collect())
            .unwrap_or_default()
    };

    // Pre-compute substitution summary map
    let sub_map: std::collections::HashMap<usize, String> = annotated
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
    let file_paths: Vec<String> = input.files.iter().map(|f| f.path.clone()).collect();
    let clusters = super::clusters::build_diff_clusters_with_paths(
        annotated,
        hunk_breadcrumbs,
        input.moved_code,
        file_index,
        &file_paths,
    );
    let cluster_start_map: std::collections::HashMap<usize, &str> = clusters
        .iter()
        .map(|cluster| (cluster.start_hunk_idx, cluster.summary.as_str()))
        .collect();

    let density_mode = input.density_mode;
    let density_all_runs = density_noise_runs(annotated, density_mode);
    let density_runs: HashMap<usize, usize> = density_all_runs
        .iter()
        .filter_map(|(&start, &count)| {
            (!input.density_fold_expanded.contains(&(file_index, start))).then_some((start, count))
        })
        .collect();
    let density_expanded_line_to_start: std::collections::HashMap<usize, usize> = density_all_runs
        .iter()
        .filter(|(start, _)| input.density_fold_expanded.contains(&(file_index, **start)))
        .flat_map(|(&start, &count)| (start..start + count).map(move |i| (i, start)))
        .collect();
    let (adaptive_runs, adaptive_expanded_line_to_start) = adaptive_hidden_runs_for_rendering(
        annotated,
        expanded,
        input.adaptive_fold_expanded,
        file_index,
    );
    let mut density_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut adaptive_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut indent_fold_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();
    let mut fold_preview_cursor_map: std::collections::HashMap<usize, FoldPreviewTarget> =
        std::collections::HashMap::new();
    let mut fold_anchor_cursor_map: std::collections::HashMap<usize, (usize, usize)> =
        std::collections::HashMap::new();

    let mut line_idx = 0;
    let mut block_idx = 0;
    let mut hunk_count: usize = 0;
    let mut current_hunk_body_start: Option<usize> = None;
    let mut current_hunk_first_code: Option<usize> = None;
    let mut current_hunk_last_code: Option<usize> = None;
    let mut hunk_header_cursor_map: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    let mut context_expand_cursor_map: std::collections::HashMap<usize, ContextExpandTarget> =
        std::collections::HashMap::new();
    let mut expanded_context_cursor_map: std::collections::HashMap<usize, ContextExpandTarget> =
        std::collections::HashMap::new();
    let mut cluster_cursor_rows = Vec::new();
    while line_idx < annotated.lines.len() {
        if hunk_count > 0 && annotated.lines[line_idx].kind != AnnotatedLineKind::HunkHeader {
            hunk_header_cursor_map.insert(row_count, hunk_count - 1);
        }
        // Density fold: signal peeks first line; other modes keep a quiet placeholder
        if let Some(&count) = density_runs.get(&line_idx) {
            fold_preview_cursor_map.insert(
                row_count,
                FoldPreviewTarget::Density {
                    file_index,
                    start: line_idx,
                },
            );
            density_fold_cursor_map.insert(row_count, (file_index, line_idx));
            current_hunk_first_code.get_or_insert(row_count);
            current_hunk_last_code = Some(row_count);
            fold_anchor_cursor_map.insert(
                row_count,
                (
                    annotated.lines[line_idx].diff_idx,
                    row_count.saturating_sub(vis_start),
                ),
            );
            if row_count >= vis_start && row_count < vis_end {
                let first = &annotated.lines[line_idx];
                let row = if density_mode == DensityMode::Signal {
                    signal_density_fold_row(first, &annotated.lines[line_idx..line_idx + count])
                } else {
                    let label = density_placeholder_label(density_mode, count);
                    SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(first.diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::Low,
                        right_importance: LineImportance::Low,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    }
                };
                rows.push(row);
            }
            row_count += 1;
            let end = line_idx + count;
            while block_idx < annotated.paired_blocks.len()
                && annotated.paired_blocks[block_idx].start < end
            {
                block_idx += 1;
            }
            line_idx = end;
            continue;
        }

        // Check if this line starts a paired block
        if block_idx < annotated.paired_blocks.len()
            && annotated.paired_blocks[block_idx].start == line_idx
        {
            // Substitution summary before paired block
            if let Some(summary) = sub_map.get(&line_idx) {
                if row_count >= vis_start && row_count < vis_end {
                    let sub_text =
                        format!(" {} {summary}", crate::ui::icons::substitution_symbol());
                    rows.push(SideBySideRow {
                        left: SideCell::Header(sub_text.clone()),
                        right: SideCell::Header(sub_text),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: None,
                        right_diff_idx: None,
                        left_importance: LineImportance::High,
                        right_importance: LineImportance::High,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
            }

            let block = &annotated.paired_blocks[block_idx];
            let block_end = block.start + block.removed_count + block.added_count;
            let all_indent_only =
                (block.start..block_end).all(|i| annotated.lines[i].is_indent_only);

            if all_indent_only
                && block.removed_count + block.added_count > 0
                && !input
                    .indent_fold_expanded
                    .contains(&(file_index, block.start))
            {
                // Folded: show single placeholder row
                record_indent_fold(
                    &mut indent_fold_cursor_map,
                    row_count,
                    file_index,
                    block.start,
                );
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                fold_preview_cursor_map.insert(
                    row_count,
                    FoldPreviewTarget::Indent {
                        file_index,
                        start: block.start,
                    },
                );
                let reindented_lines = (block.removed_count + block.added_count) / 2;
                if row_count >= vis_start && row_count < vis_end {
                    let label = format!(" ⋯ {} re-indented lines ⋯", reindented_lines);
                    rows.push(SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(annotated.lines[block.start].diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::Trivial,
                        right_importance: LineImportance::Trivial,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
                line_idx = block_end;
                block_idx += 1;
                continue;
            }

            let rem_start = block.start;
            let add_start = block.start + block.removed_count;

            for (rem_offset, add_offset) in block.side_by_side_rows() {
                let rem_idx = rem_offset.map(|o| rem_start + o);
                let add_idx = add_offset.map(|o| add_start + o);
                let expanded_run = rem_idx
                    .and_then(|idx| density_expanded_line_to_start.get(&idx))
                    .or_else(|| add_idx.and_then(|idx| density_expanded_line_to_start.get(&idx)));
                if let Some(&run_start) = expanded_run {
                    density_fold_cursor_map.insert(row_count, (file_index, run_start));
                }
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                if row_count >= vis_start && row_count < vis_end {
                    let left = match rem_idx {
                        Some(idx) => {
                            let al = &annotated.lines[idx];
                            SideCell::Removed(al.content.clone(), al.paired_content.clone())
                        }
                        None => SideCell::Empty,
                    };
                    let right = match add_idx {
                        Some(idx) => {
                            let al = &annotated.lines[idx];
                            SideCell::Added(al.content.clone(), al.paired_content.clone())
                        }
                        None => SideCell::Empty,
                    };
                    rows.push(SideBySideRow {
                        left,
                        right,
                        left_line_no: rem_idx.and_then(|idx| annotated.lines[idx].old_line),
                        right_line_no: add_idx.and_then(|idx| annotated.lines[idx].new_line),
                        left_diff_idx: rem_idx.map(|idx| annotated.lines[idx].diff_idx),
                        right_diff_idx: add_idx.map(|idx| annotated.lines[idx].diff_idx),
                        left_importance: rem_idx
                            .map(|idx| annotated.lines[idx].importance)
                            .unwrap_or(LineImportance::High),
                        right_importance: add_idx
                            .map(|idx| annotated.lines[idx].importance)
                            .unwrap_or(LineImportance::High),
                        left_reformat_significant: rem_idx
                            .is_some_and(|idx| annotated.lines[idx].is_reformat_significant),
                        right_reformat_significant: add_idx
                            .is_some_and(|idx| annotated.lines[idx].is_reformat_significant),
                        wrap_offset: 0,
                    });
                }
                // Record comment target for paired block row
                while cursor_targets.len() <= row_count {
                    cursor_targets.push(CommentTarget::None);
                    reaction_targets.push(None);
                }
                while moved_targets.len() <= row_count {
                    moved_targets.push(None);
                }
                if let Some(idx) = add_idx {
                    if let Some(line) = annotated.lines[idx].new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    let diff_idx = annotated.lines[idx].diff_idx;
                    diff_line_cursor_map.insert(diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                } else if let Some(idx) = rem_idx {
                    if let Some(line) = annotated.lines[idx].old_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    let diff_idx = annotated.lines[idx].diff_idx;
                    diff_line_cursor_map.insert(diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                }
                if let Some(idx) = rem_idx {
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    if let Some(line) = annotated.lines[idx].old_line {
                        left_cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                }
                row_count += 1;

                // Comments for removed line
                if let Some(idx) = rem_idx {
                    let diff_idx = annotated.lines[idx].diff_idx;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                // Comments for added line
                if let Some(idx) = add_idx {
                    let diff_idx = annotated.lines[idx].diff_idx;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
            }

            line_idx = block.start + block.removed_count + block.added_count;
            block_idx += 1;
        } else {
            let aline = &annotated.lines[line_idx];
            // Adaptive hidden: skip and show placeholder for consecutive hidden runs
            if let Some(&count) = adaptive_runs.get(&line_idx) {
                let run_start = line_idx;
                line_idx += count;
                fold_preview_cursor_map.insert(
                    row_count,
                    FoldPreviewTarget::Adaptive {
                        file_index,
                        start: run_start,
                    },
                );
                adaptive_fold_cursor_map.insert(row_count, (file_index, run_start));
                fold_anchor_cursor_map.insert(
                    row_count,
                    (
                        annotated.lines[run_start].diff_idx,
                        row_count.saturating_sub(vis_start),
                    ),
                );
                current_hunk_first_code.get_or_insert(row_count);
                current_hunk_last_code = Some(row_count);
                if row_count >= vis_start && row_count < vis_end {
                    let label = format!(" ⋯ {} lines ⋯", count);
                    rows.push(SideBySideRow {
                        left: SideCell::Fold(label.clone()),
                        right: SideCell::Fold(label),
                        left_line_no: None,
                        right_line_no: None,
                        left_diff_idx: Some(annotated.lines[run_start].diff_idx),
                        right_diff_idx: None,
                        left_importance: LineImportance::High,
                        right_importance: LineImportance::High,
                        left_reformat_significant: false,
                        right_reformat_significant: false,
                        wrap_offset: 0,
                    });
                }
                row_count += 1;
                continue;
            }
            match aline.kind {
                AnnotatedLineKind::HunkHeader => {
                    // Emit expanded context below previous hunk, then separator between hunks.
                    if hunk_count > 0 {
                        let prev_hunk = hunk_count - 1;
                        if let Some(body_start) = current_hunk_body_start.take() {
                            record_hunk_body_expand_targets(
                                &mut context_expand_cursor_map,
                                prev_hunk,
                                body_start,
                                row_count,
                                current_hunk_first_code.take(),
                                current_hunk_last_code.take(),
                            );
                        }
                        let below_target = ContextExpandTarget::below(prev_hunk);
                        if let Some(exp_lines) = expanded.get(&(file_index, below_target)) {
                            let exp_range =
                                below_context_window(&hunks, prev_hunk, exp_lines.len());
                            for (i, line) in exp_lines.iter().enumerate() {
                                expanded_context_cursor_map.insert(row_count, below_target);
                                if row_count >= vis_start && row_count < vis_end {
                                    let old_line = exp_range
                                        .as_ref()
                                        .map(|range| range.old_start + i)
                                        .unwrap_or(i + 1);
                                    let new_line = exp_range
                                        .as_ref()
                                        .map(|range| range.new_start + i)
                                        .unwrap_or(i + 1);
                                    rows.push(expanded_context_row(line, old_line, new_line));
                                }
                                while cursor_targets.len() <= row_count {
                                    cursor_targets.push(CommentTarget::None);
                                    reaction_targets.push(None);
                                }
                                while moved_targets.len() <= row_count {
                                    moved_targets.push(None);
                                }
                                row_count += 1;
                            }
                        }
                        context_expand_cursor_map.insert(row_count, below_target);
                        if row_count >= vis_start && row_count < vis_end {
                            rows.push(SideBySideRow {
                                left: SideCell::Empty,
                                right: SideCell::Empty,
                                left_line_no: None,
                                right_line_no: None,
                                left_diff_idx: None,
                                right_diff_idx: None,
                                left_importance: LineImportance::High,
                                right_importance: LineImportance::High,
                                left_reformat_significant: false,
                                right_reformat_significant: false,
                                wrap_offset: 0,
                            });
                        }
                        row_count += 1;
                    }
                    let above_target = ContextExpandTarget::above(hunk_count);
                    let bc = hunk_breadcrumbs.get(hunk_count).cloned().flatten();
                    if let Some(summary) = cluster_start_map.get(&hunk_count) {
                        cluster_cursor_rows.push(row_count);
                        hunk_header_cursor_map.insert(row_count, hunk_count);
                        context_expand_cursor_map.insert(row_count, above_target);
                        if row_count >= vis_start && row_count < vis_end {
                            rows.push(cluster_header_row(summary));
                        }
                        row_count += 1;
                    }
                    if let Some(exp_lines) = expanded.get(&(file_index, above_target)) {
                        let exp_range =
                            expanded_context_window(&hunks, hunk_count, exp_lines.len());
                        for (i, line) in exp_lines.iter().enumerate() {
                            expanded_context_cursor_map.insert(row_count, above_target);
                            if row_count >= vis_start && row_count < vis_end {
                                let old_line = exp_range
                                    .as_ref()
                                    .map(|range| range.old_start + i)
                                    .unwrap_or(i + 1);
                                let new_line = exp_range
                                    .as_ref()
                                    .map(|range| range.new_start + i)
                                    .unwrap_or(i + 1);
                                rows.push(expanded_context_row(line, old_line, new_line));
                            }
                            while cursor_targets.len() <= row_count {
                                cursor_targets.push(CommentTarget::None);
                                reaction_targets.push(None);
                            }
                            while moved_targets.len() <= row_count {
                                moved_targets.push(None);
                            }
                            row_count += 1;
                        }
                    }
                    hunk_count += 1;
                    hunk_header_cursor_map.insert(row_count, hunk_count - 1);
                    context_expand_cursor_map.insert(row_count, above_target);
                    fold_anchor_cursor_map.insert(
                        row_count,
                        (aline.diff_idx, row_count.saturating_sub(vis_start)),
                    );
                    if row_count >= vis_start && row_count < vis_end {
                        let header_badge = hunk_review_hints.get(hunk_count - 1).copied().flatten();
                        let hidden_gap =
                            remaining_hidden_gap(&hunks, expanded, file_index, hunk_count - 1);
                        rows.push(SideBySideRow {
                            left: SideCell::HunkHeader(
                                aline.content.clone(),
                                bc.clone(),
                                header_badge,
                                hidden_gap,
                            ),
                            right: SideCell::HunkHeader(
                                aline.content.clone(),
                                bc,
                                header_badge,
                                hidden_gap,
                            ),
                            left_line_no: None,
                            right_line_no: None,
                            left_diff_idx: None,
                            right_diff_idx: None,
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    row_count += 1;
                    current_hunk_body_start = Some(row_count);
                    current_hunk_first_code = None;
                    current_hunk_last_code = None;
                }
                AnnotatedLineKind::Context => {
                    if let Some(&run_start) = density_expanded_line_to_start.get(&line_idx) {
                        density_fold_cursor_map.insert(row_count, (file_index, run_start));
                    }
                    if let Some(&run_start) = adaptive_expanded_line_to_start.get(&line_idx) {
                        adaptive_fold_cursor_map.insert(row_count, (file_index, run_start));
                    }
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        let ctx = aline.content.clone();
                        rows.push(SideBySideRow {
                            left: SideCell::Context(ctx.clone()),
                            right: SideCell::Context(ctx),
                            left_line_no: aline.old_line,
                            right_line_no: aline.new_line,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: Some(aline.diff_idx),
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    if let Some(line) = aline.new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    if let Some(line) = aline.old_line {
                        left_cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                AnnotatedLineKind::Header => {
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Header(aline.content.clone()),
                            right: SideCell::Empty,
                            left_line_no: None,
                            right_line_no: None,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: None,
                            left_importance: LineImportance::High,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    row_count += 1;
                }
                AnnotatedLineKind::Added => {
                    push_moved_block_header(
                        &mut rows,
                        &mut row_count,
                        &mut moved_targets,
                        vis_start,
                        vis_end,
                        input.moved_code,
                        input.files,
                        file_index,
                        &file_path,
                        aline.diff_idx,
                        aline.kind,
                    );
                    // Standalone added line (not in a paired block)
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Empty,
                            right: SideCell::Added(aline.content.clone(), None),
                            left_line_no: None,
                            right_line_no: aline.new_line,
                            left_diff_idx: None,
                            right_diff_idx: Some(aline.diff_idx),
                            left_importance: LineImportance::High,
                            right_importance: aline.importance,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    while moved_targets.len() <= row_count {
                        moved_targets.push(None);
                    }
                    if let Some(line) = aline.new_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "RIGHT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    diff_line_cursor_map.insert(aline.diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, aline.diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
                AnnotatedLineKind::Removed => {
                    push_moved_block_header(
                        &mut rows,
                        &mut row_count,
                        &mut moved_targets,
                        vis_start,
                        vis_end,
                        input.moved_code,
                        input.files,
                        file_index,
                        &file_path,
                        aline.diff_idx,
                        aline.kind,
                    );
                    // Should not happen: all removed lines are in paired blocks
                    // But handle gracefully just in case
                    current_hunk_first_code.get_or_insert(row_count);
                    current_hunk_last_code = Some(row_count);
                    if row_count >= vis_start && row_count < vis_end {
                        rows.push(SideBySideRow {
                            left: SideCell::Removed(aline.content.clone(), None),
                            right: SideCell::Empty,
                            left_line_no: aline.old_line,
                            right_line_no: None,
                            left_diff_idx: Some(aline.diff_idx),
                            right_diff_idx: None,
                            left_importance: aline.importance,
                            right_importance: LineImportance::High,
                            left_reformat_significant: false,
                            right_reformat_significant: false,
                            wrap_offset: 0,
                        });
                    }
                    while cursor_targets.len() <= row_count {
                        cursor_targets.push(CommentTarget::None);
                        reaction_targets.push(None);
                    }
                    while moved_targets.len() <= row_count {
                        moved_targets.push(None);
                    }
                    if let Some(line) = aline.old_line {
                        cursor_targets[row_count] = CommentTarget::Line {
                            path: file_path.clone(),
                            line,
                            side: "LEFT".to_string(),
                            start_line: None,
                            start_side: None,
                        };
                    }
                    left_cursor_targets.resize(row_count + 1, CommentTarget::None);
                    left_cursor_targets[row_count] = cursor_targets[row_count].clone();
                    diff_line_cursor_map.insert(aline.diff_idx, row_count);
                    if let Some(partner) = input.moved_code.partner(file_index, aline.diff_idx) {
                        moved_targets[row_count] = Some(MovedJumpTarget {
                            file_index: partner.partner_file_index,
                            diff_idx: partner.partner_diff_idx,
                        });
                    }
                    row_count += 1;
                    insert_comments(
                        &mut rows,
                        &mut row_count,
                        aline.diff_idx,
                        annotated,
                        threads_slice,
                        pending_slice,
                        &mut cursor_targets,
                        &mut reaction_targets,
                    );
                }
            }
            line_idx += 1;
        }
    }

    if hunk_count > 0 {
        let last_hunk = hunk_count - 1;
        if let Some(body_start) = current_hunk_body_start.take() {
            record_hunk_body_expand_targets(
                &mut context_expand_cursor_map,
                last_hunk,
                body_start,
                row_count,
                current_hunk_first_code.take(),
                current_hunk_last_code.take(),
            );
        }
        let tail_target = ContextExpandTarget::below(last_hunk);
        if let Some(exp_lines) = expanded.get(&(file_index, tail_target)) {
            let exp_range = below_context_window(&hunks, last_hunk, exp_lines.len());
            for (i, line) in exp_lines.iter().enumerate() {
                expanded_context_cursor_map.insert(row_count, tail_target);
                if row_count >= vis_start && row_count < vis_end {
                    let old_line = exp_range
                        .as_ref()
                        .map(|range| range.old_start + i)
                        .unwrap_or(i + 1);
                    let new_line = exp_range
                        .as_ref()
                        .map(|range| range.new_start + i)
                        .unwrap_or(i + 1);
                    rows.push(expanded_context_row(line, old_line, new_line));
                }
                while cursor_targets.len() <= row_count {
                    cursor_targets.push(CommentTarget::None);
                    reaction_targets.push(None);
                }
                while moved_targets.len() <= row_count {
                    moved_targets.push(None);
                }
                row_count += 1;
            }
        }
    }

    cursor_targets.truncate(row_count);
    left_cursor_targets.resize(row_count, CommentTarget::None);
    reaction_targets.truncate(row_count);
    moved_targets.truncate(row_count);
    let maps = DiffCursorMaps {
        hunk_header: Arc::new(hunk_header_cursor_map),
        context_expand: Arc::new(context_expand_cursor_map),
        expanded_context: Arc::new(expanded_context_cursor_map),
        density_fold: Arc::new(density_fold_cursor_map),
        adaptive_fold: Arc::new(adaptive_fold_cursor_map),
        fold_anchor: Arc::new(fold_anchor_cursor_map),
        indent_fold: Arc::new(indent_fold_cursor_map),
        fold_preview: Arc::new(fold_preview_cursor_map),
        comments: Arc::new(cursor_targets),
        left_comments: Arc::new(left_cursor_targets),
        reactions: Arc::new(reaction_targets),
        moved: Arc::new(moved_targets),
        diff_lines: Arc::new(diff_line_cursor_map),
        cluster_rows: Arc::new(cluster_cursor_rows),
    };
    if let Some(wrap_width) = input.code_wrap_width
        && vis_start == 0
        && vis_end == usize::MAX
    {
        return expand_side_rows_for_wrap(rows, maps, wrap_width);
    }
    (rows, row_count, maps)
}

fn expand_side_rows_for_wrap(
    rows: Vec<SideBySideRow>,
    maps: DiffCursorMaps,
    wrap_width: usize,
) -> (Vec<SideBySideRow>, usize, DiffCursorMaps) {
    let mut expanded_rows = Vec::with_capacity(rows.len());
    let mut old_to_new: Vec<(usize, usize)> = Vec::with_capacity(rows.len());

    let mut comments = Vec::with_capacity(maps.comments.len());
    let mut left_comments = Vec::with_capacity(maps.left_comments.len());
    let mut reactions = Vec::with_capacity(maps.reactions.len());
    let mut moved = Vec::with_capacity(maps.moved.len());

    for (old_idx, row) in rows.into_iter().enumerate() {
        let left_count =
            side_cell_content(&row.left).map_or(1, |s| wrapped_code_row_count(s, wrap_width));
        let right_count =
            side_cell_content(&row.right).map_or(1, |s| wrapped_code_row_count(s, wrap_width));
        let visual_count = left_count.max(right_count).max(1);
        let new_start = expanded_rows.len();
        old_to_new.push((new_start, visual_count));

        let c_target = maps
            .comments
            .get(old_idx)
            .cloned()
            .unwrap_or(CommentTarget::None);
        let lc_target = maps
            .left_comments
            .get(old_idx)
            .cloned()
            .unwrap_or(CommentTarget::None);
        let r_target = maps.reactions.get(old_idx).cloned().flatten();
        let m_target = maps.moved.get(old_idx).copied().flatten();

        for k in 0..visual_count {
            if k == 0 {
                expanded_rows.push(row.clone());
            } else {
                let mut cont = row.clone();
                cont.wrap_offset = k;
                cont.left_line_no = None;
                cont.right_line_no = None;
                expanded_rows.push(cont);
            }
            comments.push(c_target.clone());
            left_comments.push(lc_target.clone());
            reactions.push(r_target.clone());
            moved.push(m_target);
        }
    }

    fn remap_row_map<V: Copy>(
        orig: &HashMap<usize, V>,
        old_to_new: &[(usize, usize)],
    ) -> HashMap<usize, V> {
        let mut out = HashMap::with_capacity(orig.len());
        for (&old_row, &val) in orig {
            if let Some(&(start, count)) = old_to_new.get(old_row) {
                for r in start..start + count {
                    out.insert(r, val);
                }
            }
        }
        out
    }

    let diff_lines: HashMap<usize, usize> = maps
        .diff_lines
        .iter()
        .filter_map(|(&diff_idx, &old_row)| {
            old_to_new
                .get(old_row)
                .map(|&(new_start, _)| (diff_idx, new_start))
        })
        .collect();
    let cluster_rows: Vec<usize> = maps
        .cluster_rows
        .iter()
        .filter_map(|&old_row| old_to_new.get(old_row).map(|&(new_start, _)| new_start))
        .collect();

    let total = expanded_rows.len();
    let new_maps = DiffCursorMaps {
        hunk_header: Arc::new(remap_row_map(&maps.hunk_header, &old_to_new)),
        context_expand: Arc::new(remap_row_map(&maps.context_expand, &old_to_new)),
        expanded_context: Arc::new(remap_row_map(&maps.expanded_context, &old_to_new)),
        density_fold: Arc::new(remap_row_map(&maps.density_fold, &old_to_new)),
        adaptive_fold: Arc::new(remap_row_map(&maps.adaptive_fold, &old_to_new)),
        fold_anchor: Arc::new(remap_row_map(&maps.fold_anchor, &old_to_new)),
        indent_fold: Arc::new(remap_row_map(&maps.indent_fold, &old_to_new)),
        fold_preview: Arc::new(remap_row_map(&maps.fold_preview, &old_to_new)),
        comments: Arc::new(comments),
        left_comments: Arc::new(left_comments),
        reactions: Arc::new(reactions),
        moved: Arc::new(moved),
        diff_lines: Arc::new(diff_lines),
        cluster_rows: Arc::new(cluster_rows),
    };
    (expanded_rows, total, new_maps)
}

#[cfg(test)]
pub(super) fn build_side_by_side_from_annotated(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    app: &App,
    hunk_breadcrumbs: &[Option<String>],
) -> (Vec<SideBySideRow>, usize) {
    build_side_by_side_from_annotated_with_wrap(
        annotated,
        threads_slice,
        pending_slice,
        vis_start,
        vis_end,
        app,
        hunk_breadcrumbs,
        80,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_side_by_side_from_annotated_with_wrap(
    annotated: &AnnotatedDiff,
    threads_slice: &[CommentThread],
    pending_slice: &[PendingReviewComment],
    vis_start: usize,
    vis_end: usize,
    app: &App,
    hunk_breadcrumbs: &[Option<String>],
    comment_wrap_width: usize,
    code_wrap_width: Option<usize>,
) -> (Vec<SideBySideRow>, usize) {
    let input = SideLayoutInput {
        files: app.diff_files(),
        file_index: app.diff_file_index(),
        comments_version: app.comments_version(),
        syntax_ctx: (app.syntax_set(), app.theme()),
        ignore_whitespace: app.diff_ignore_whitespace(),
        expanded_ranges: app.expanded_ranges(),
        adaptive_fold_expanded: app.adaptive_fold_expanded(),
        density_mode: app.density_mode(),
        density_fold_expanded: app.density_fold_expanded(),
        indent_fold_expanded: app.indent_fold_expanded(),
        moved_code: app.moved_code(),
        comment_wrap_width,
        code_wrap_width,
    };
    let (rows, row_count, maps) = build_side_by_side_layout(
        annotated,
        threads_slice,
        pending_slice,
        vis_start,
        vis_end,
        &input,
        hunk_breadcrumbs,
    );
    app.restore_diff_cursor_maps(&maps);
    (rows, row_count)
}

struct SideRowsView<'a> {
    file: &'a DiffFile,
    file_index: usize,
    syntax: &'a syntect::parsing::SyntaxReference,
    syntax_context: &'a dyn super::syntax::SyntaxContext,
    all_rows: &'a [SideBySideRow],
    hunk_header_rows: &'a [usize],
    diff_idx_map: &'a HashMap<usize, usize>,
    file_highlights: &'a super::syntax::FileHighlights,
    hidden_comment_lines: Option<&'a (HashSet<u64>, HashSet<u64>)>,
    diff_query: &'a str,
    has_search: bool,
    focus_match_idx: Option<usize>,
    focused: bool,
    show_ws: bool,
    scroll: usize,
    cursor: usize,
    h_scroll: usize,
    code_wrap_width: Option<usize>,
    line_length_indicator: Option<usize>,
    selection_anchor: Option<usize>,
    moved_code: &'a MovedCodeMap,
}

fn render_side_rows(
    frame: &mut Frame,
    view: SideRowsView<'_>,
    content_area: ratatui::layout::Rect,
) -> bool {
    let SideRowsView {
        file,
        file_index,
        syntax,
        syntax_context,
        all_rows,
        hunk_header_rows,
        diff_idx_map,
        file_highlights,
        hidden_comment_lines,
        diff_query,
        has_search,
        focus_match_idx,
        focused,
        show_ws,
        scroll,
        cursor,
        h_scroll,
        code_wrap_width,
        line_length_indicator,
        selection_anchor,
        moved_code,
    } = view;
    let visible_end = scroll + content_area.height as usize;
    let visible_rows = &all_rows[scroll.min(all_rows.len())..visible_end.min(all_rows.len())];

    // Use cached max line number from DiffFile
    let max_ln = file.max_line();
    let ln_width = if max_ln == 0 {
        0
    } else {
        format!("{max_ln}").len() + 1
    };

    // Count search matches in rendered side-by-side rows before scroll position
    let mut match_counter: usize = 0;
    if has_search {
        for row in &all_rows[..scroll.min(all_rows.len())] {
            if row.wrap_offset > 0 {
                continue;
            }
            if is_left_diff_match(&row.left, diff_query) {
                match_counter += 1;
            }
            if is_right_diff_match(&row.right, diff_query) {
                match_counter += 1;
            }
        }
    }

    let mut left_gutter_items: Vec<ListItem> = Vec::new();
    let mut left_gap_items: Vec<ListItem> = Vec::new();
    let mut left_ln_items: Vec<ListItem> = Vec::new();
    let mut left_items: Vec<ListItem> = Vec::new();
    let mut right_gutter_items: Vec<ListItem> = Vec::new();
    let mut right_gap_items: Vec<ListItem> = Vec::new();
    let mut right_ln_items: Vec<ListItem> = Vec::new();
    let mut right_items: Vec<ListItem> = Vec::new();
    let ln_style = Style::default().fg(fg_line_number());
    let half_w_for_clip = content_area.width.saturating_sub(1) / 2;
    let right_half_w_for_clip = content_area.width.saturating_sub(1 + half_w_for_clip);
    let side_prefix_w = if ln_width > 0 { 2 + ln_width } else { 1 };
    let left_code_w = (half_w_for_clip as usize).saturating_sub(side_prefix_w);
    let right_code_w = (right_half_w_for_clip as usize).saturating_sub(side_prefix_w);
    let mut any_right_overflow = false;

    for (vi, row) in visible_rows.iter().enumerate() {
        let abs_line = scroll + vi;
        let is_cursor_line = focused && abs_line == cursor;
        let left_dl = has_search && is_left_diff_match(&row.left, diff_query);
        let right_dl = has_search && is_right_diff_match(&row.right, diff_query);

        let (left_focused, right_focused) = if row.wrap_offset == 0 {
            let lf = left_dl && focus_match_idx == Some(match_counter);
            if left_dl {
                match_counter += 1;
            }
            let rf = if matches!(
                &row.right,
                SideCell::Context(_) | SideCell::ExpandedContext(_)
            ) {
                lf
            } else {
                right_dl && focus_match_idx == Some(match_counter)
            };
            if right_dl {
                match_counter += 1;
            }
            (lf, rf)
        } else {
            let (lf_idx, rf_idx) = match (left_dl, right_dl) {
                (true, true) => (
                    match_counter.saturating_sub(2),
                    match_counter.saturating_sub(1),
                ),
                (true, false) => (match_counter.saturating_sub(1), match_counter),
                (false, true) => (match_counter, match_counter.saturating_sub(1)),
                (false, false) => (match_counter, match_counter),
            };
            let lf = left_dl && focus_match_idx == Some(lf_idx);
            let rf = if matches!(
                &row.right,
                SideCell::Context(_) | SideCell::ExpandedContext(_)
            ) {
                lf
            } else {
                right_dl && focus_match_idx == Some(rf_idx)
            };
            (lf, rf)
        };

        let left_matches = has_search && side_cell_matches(&row.left, diff_query);
        let right_matches = has_search && side_cell_matches(&row.right, diff_query);

        let left_moved = row
            .left_diff_idx
            .is_some_and(|idx| moved_code.is_moved(file_index, idx));
        let right_moved = row
            .right_diff_idx
            .is_some_and(|idx| moved_code.is_moved(file_index, idx));
        let left_pre = row
            .left_diff_idx
            .and_then(|di| diff_idx_map.get(&di))
            .and_then(|&ai| file_highlights.get(ai))
            .map(|v| v.as_slice());
        let right_pre = row
            .right_diff_idx
            .and_then(|di| diff_idx_map.get(&di))
            .and_then(|&ai| file_highlights.get(ai))
            .map(|v| v.as_slice());
        let mut left_line = side_cell_to_line(
            &row.left,
            syntax,
            syntax_context,
            left_code_w as u16,
            left_moved,
            row.left_importance < LineImportance::Medium,
            row.left_reformat_significant,
            left_pre,
            show_ws,
        );
        let mut right_line = side_cell_to_line(
            &row.right,
            syntax,
            syntax_context,
            right_code_w as u16,
            right_moved,
            row.right_importance < LineImportance::Medium,
            row.right_reformat_significant,
            right_pre,
            show_ws,
        );
        if code_wrap_width.is_none()
            && let Some(limit) = line_length_indicator
        {
            if let Some(content) = side_cell_content(&row.left) {
                left_line = append_line_length_marker(left_line, content, limit);
            }
            if let Some(content) = side_cell_content(&row.right) {
                right_line = append_line_length_marker(right_line, content, limit);
            }
        }
        if left_matches {
            left_line = highlight_search_in_line(left_line, diff_query, left_focused);
        }
        if right_matches {
            right_line = highlight_search_in_line(right_line, diff_query, right_focused);
        }
        let mut left_has_wrap_cont = false;
        let mut right_has_wrap_cont = false;
        if let Some(wrap_w) = code_wrap_width {
            if side_cell_content(&row.left).is_some() {
                let wrapped = wrap_styled_code_line(left_line, wrap_w);
                left_has_wrap_cont = row.wrap_offset > 0 && row.wrap_offset < wrapped.len();
                left_line = wrapped.get(row.wrap_offset).cloned().unwrap_or_default();
            } else if row.wrap_offset > 0 {
                left_line = Line::default();
            }
            if side_cell_content(&row.right).is_some() {
                let wrapped = wrap_styled_code_line(right_line, wrap_w);
                right_has_wrap_cont = row.wrap_offset > 0 && row.wrap_offset < wrapped.len();
                right_line = wrapped.get(row.wrap_offset).cloned().unwrap_or_default();
            } else if row.wrap_offset > 0 {
                right_line = Line::default();
            }
        } else {
            if side_cell_content(&row.left).is_some() {
                let (clipped, overflow) = clip_line_horizontal(left_line, h_scroll, left_code_w);
                left_line = clipped;
                any_right_overflow |= overflow;
            }
            if side_cell_content(&row.right).is_some() {
                let (clipped, overflow) = clip_line_horizontal(right_line, h_scroll, right_code_w);
                right_line = clipped;
                any_right_overflow |= overflow;
            }
        }
        let anchor = selection_anchor;
        let is_selected = focused
            && anchor.is_some_and(|a| {
                let (s, e) = (a.min(cursor), a.max(cursor));
                abs_line >= s && abs_line <= e
            });
        let sel_bg = bg_range_selection();
        if is_selected {
            left_line = selection_highlight_line(left_line, sel_bg);
            right_line = selection_highlight_line(right_line, sel_bg);
        } else if is_cursor_line {
            left_line = cursor_highlight_line(left_line);
            right_line = cursor_highlight_line(right_line);
        }
        let mut left_item = ListItem::new(left_line);
        let mut right_item = ListItem::new(right_line);
        if is_selected {
            left_item = left_item.style(Style::default().bg(sel_bg));
        } else if left_matches {
            let bg = if left_focused {
                crate::ui::theme::search_match_focused_bg()
            } else {
                crate::ui::theme::search_match_bg()
            };
            let bg = if is_cursor_line {
                brighten_color(bg)
            } else {
                bg
            };
            left_item = left_item.style(Style::default().bg(bg));
        } else if is_cursor_line {
            let bg = side_cell_bg(&row.left, left_moved)
                .map(brighten_color)
                .unwrap_or(cursor_bg());
            left_item = left_item.style(Style::default().bg(bg));
        } else if let Some(bg) = side_cell_bg(&row.left, left_moved) {
            left_item = left_item.style(Style::default().bg(bg));
        }
        if is_selected {
            right_item = right_item.style(Style::default().bg(sel_bg));
        } else if right_matches {
            let bg = if right_focused {
                crate::ui::theme::search_match_focused_bg()
            } else {
                crate::ui::theme::search_match_bg()
            };
            let bg = if is_cursor_line {
                brighten_color(bg)
            } else {
                bg
            };
            right_item = right_item.style(Style::default().bg(bg));
        } else if is_cursor_line {
            let bg = side_cell_bg(&row.right, right_moved)
                .map(brighten_color)
                .unwrap_or(cursor_bg());
            right_item = right_item.style(Style::default().bg(bg));
        } else if let Some(bg) = side_cell_bg(&row.right, right_moved) {
            right_item = right_item.style(Style::default().bg(bg));
        }

        // Build line number and gutter items
        let left_is_fold = matches!(&row.left, SideCell::Fold(_));
        let right_is_fold = matches!(&row.right, SideCell::Fold(_));
        let left_is_hunk = matches!(&row.left, SideCell::HunkHeader(_, _, _, _));
        let right_is_hunk = matches!(&row.right, SideCell::HunkHeader(_, _, _, _));
        let left_is_expanded = matches!(&row.left, SideCell::ExpandedContext(_));
        let right_is_expanded = matches!(&row.right, SideCell::ExpandedContext(_));
        let left_marker = if left_moved {
            row.left_diff_idx.and_then(|di| {
                moved_code.partner(file_index, di).map(|partner| {
                    moved_row_marker(all_rows, abs_line, di, row.left_line_no, partner, false)
                })
            })
        } else {
            None
        };
        let right_marker = if right_moved {
            row.right_diff_idx.and_then(|di| {
                moved_code.partner(file_index, di).map(|partner| {
                    moved_row_marker(all_rows, abs_line, di, row.right_line_no, partner, true)
                })
            })
        } else {
            None
        };
        let left_gutter =
            side_cell_gutter_colors(&row.left, left_moved, row.left_importance, left_marker);
        let right_gutter =
            side_cell_gutter_colors(&row.right, right_moved, row.right_importance, right_marker);
        let expanded_bg = crate::ui::theme::expanded_context_bg();
        let expanded_ln_style = Style::default()
            .fg(crate::ui::theme::expanded_context_ln())
            .bg(expanded_bg);

        if ln_width > 0 {
            let left_ln_text = if left_is_hunk {
                "─".repeat(ln_width)
            } else if row.wrap_offset > 0 {
                if left_has_wrap_cont {
                    format!("{:>w$} ", "↪", w = ln_width.saturating_sub(1))
                } else {
                    " ".repeat(ln_width)
                }
            } else if left_is_fold {
                fold_placeholder_gutter(ln_width as u16)
            } else if left_moved {
                if let Some(di) = row.left_diff_idx {
                    if let Some(partner) = moved_code.partner(file_index, di) {
                        if let Some(marker) =
                            moved_line_no_marker(file_index, AnnotatedLineKind::Removed, partner)
                        {
                            format!("{marker:>w$} ", w = ln_width - 1)
                        } else {
                            match row.left_line_no {
                                Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                                None => " ".repeat(ln_width),
                            }
                        }
                    } else {
                        match row.left_line_no {
                            Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                            None => " ".repeat(ln_width),
                        }
                    }
                } else {
                    " ".repeat(ln_width)
                }
            } else {
                match row.left_line_no {
                    Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                    None => " ".repeat(ln_width),
                }
            };
            let right_ln_text = if right_is_hunk {
                "─".repeat(ln_width)
            } else if row.wrap_offset > 0 {
                if right_has_wrap_cont {
                    format!("{:>w$} ", "↪", w = ln_width.saturating_sub(1))
                } else {
                    " ".repeat(ln_width)
                }
            } else if right_is_fold {
                fold_placeholder_gutter(ln_width as u16)
            } else if right_moved {
                if let Some(di) = row.right_diff_idx {
                    if let Some(partner) = moved_code.partner(file_index, di) {
                        if let Some(marker) =
                            moved_line_no_marker(file_index, AnnotatedLineKind::Added, partner)
                        {
                            format!("{marker:>w$} ", w = ln_width - 1)
                        } else {
                            match row.right_line_no {
                                Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                                None => " ".repeat(ln_width),
                            }
                        }
                    } else {
                        match row.right_line_no {
                            Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                            None => " ".repeat(ln_width),
                        }
                    }
                } else {
                    " ".repeat(ln_width)
                }
            } else {
                match row.right_line_no {
                    Some(n) => format!("{n:>w$} ", w = ln_width - 1),
                    None => " ".repeat(ln_width),
                }
            };
            let left_has_hidden_comment = hidden_comment_lines
                .as_ref()
                .is_some_and(|(old_set, _)| row.left_line_no.is_some_and(|l| old_set.contains(&l)));
            let right_has_hidden_comment =
                hidden_comment_lines.as_ref().is_some_and(|(_, new_set)| {
                    row.right_line_no.is_some_and(|l| new_set.contains(&l))
                });
            let left_ln_style = if is_selected {
                Style::default()
                    .fg(super::syntax::fg_ln_cursor())
                    .bg(sel_bg)
            } else if is_cursor_line {
                let bg = left_gutter
                    .map(|(_, bg, _)| brighten_color(bg))
                    .unwrap_or(cursor_bg());
                Style::default().fg(super::syntax::fg_ln_cursor()).bg(bg)
            } else if left_is_hunk {
                Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header())
            } else if let Some((_, bg, _)) = left_gutter {
                Style::default().fg(crate::ui::theme::white()).bg(bg)
            } else if left_has_hidden_comment {
                Style::default()
                    .fg(super::syntax::fg_hidden_comment())
                    .bg(super::syntax::bg_hidden_comment())
            } else if left_is_expanded {
                expanded_ln_style
            } else if left_is_fold {
                Style::default().fg(super::syntax::fg_fold()).bg(bg_fold())
            } else {
                ln_style
            };
            let right_ln_style = if is_selected {
                Style::default()
                    .fg(super::syntax::fg_ln_cursor())
                    .bg(sel_bg)
            } else if is_cursor_line {
                let bg = right_gutter
                    .map(|(_, bg, _)| brighten_color(bg))
                    .unwrap_or(cursor_bg());
                Style::default().fg(super::syntax::fg_ln_cursor()).bg(bg)
            } else if right_is_hunk {
                Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header())
            } else if let Some((_, bg, _)) = right_gutter {
                Style::default().fg(crate::ui::theme::white()).bg(bg)
            } else if right_has_hidden_comment {
                Style::default()
                    .fg(super::syntax::fg_hidden_comment())
                    .bg(super::syntax::bg_hidden_comment())
            } else if right_is_expanded {
                expanded_ln_style
            } else if right_is_fold {
                Style::default().fg(super::syntax::fg_fold()).bg(bg_fold())
            } else {
                ln_style
            };
            let mut left_ln_item =
                ListItem::new(Line::from(Span::styled(left_ln_text, left_ln_style)));
            let mut right_ln_item =
                ListItem::new(Line::from(Span::styled(right_ln_text, right_ln_style)));
            if let Some(bg) = left_ln_style.bg {
                left_ln_item = left_ln_item.style(Style::default().bg(bg));
            }
            if let Some(bg) = right_ln_style.bg {
                right_ln_item = right_ln_item.style(Style::default().bg(bg));
            }
            left_ln_items.push(left_ln_item);
            right_ln_items.push(right_ln_item);
        }

        let make_gutter_pair = |gutter: Option<(Color, Color, &'static str)>,
                                sign_char: &'static str,
                                is_hunk: bool,
                                is_expanded: bool,
                                is_fold: bool|
         -> (ListItem<'static>, ListItem<'static>) {
            if is_selected {
                let (bar_ch, bar_fg, sign_ch) = match gutter {
                    Some((fg, _, ch)) => (ch, fg, sign_char),
                    None if is_hunk => ("─", fg_hunk_sep(), "─"),
                    None => (" ", fg_hunk_sep(), " "),
                };
                (
                    ListItem::new(Span::styled(bar_ch, Style::default().fg(bar_fg).bg(sel_bg))),
                    ListItem::new(Span::styled(
                        sign_ch,
                        Style::default().fg(bar_fg).bg(sel_bg),
                    )),
                )
            } else if is_cursor_line {
                match gutter {
                    Some((fg, bg, ch)) => {
                        let bg = brighten_color(bg);
                        (
                            ListItem::new(Span::styled(ch, Style::default().fg(fg).bg(bg))),
                            ListItem::new(Span::styled(sign_char, Style::default().fg(fg).bg(bg))),
                        )
                    }
                    None if is_hunk => {
                        let style = Style::default().fg(fg_hunk_sep()).bg(cursor_bg());
                        (
                            ListItem::new(Span::styled("─", style)),
                            ListItem::new(Span::styled("─", style)),
                        )
                    }
                    None => {
                        let style = Style::default().bg(cursor_bg());
                        (
                            ListItem::new(Span::styled(" ", style)),
                            ListItem::new(Span::styled(" ", style)),
                        )
                    }
                }
            } else if let Some((fg, bg, ch)) = gutter {
                (
                    ListItem::new(Span::styled(ch, Style::default().fg(fg).bg(bg))),
                    ListItem::new(Span::styled(sign_char, Style::default().fg(fg).bg(bg))),
                )
            } else if is_hunk {
                let style = Style::default().fg(fg_hunk_sep()).bg(bg_hunk_header());
                (
                    ListItem::new(Span::styled("─", style)),
                    ListItem::new(Span::styled("─", style)),
                )
            } else if is_expanded {
                let style = Style::default().bg(expanded_bg);
                (
                    ListItem::new(Span::styled(" ", style)),
                    ListItem::new(Span::styled(" ", style)),
                )
            } else if is_fold {
                let style = Style::default().bg(bg_fold());
                (
                    ListItem::new(Span::styled(" ", style)),
                    ListItem::new(Span::styled(" ", style)),
                )
            } else {
                (ListItem::new(Span::raw(" ")), ListItem::new(Span::raw(" ")))
            }
        };

        let left_sign = if row.wrap_offset == 0 && matches!(row.left, SideCell::Removed(_, _)) {
            "-"
        } else {
            " "
        };
        let right_sign = if row.wrap_offset == 0 && matches!(row.right, SideCell::Added(_, _)) {
            "+"
        } else {
            " "
        };
        let (lg, lgap) = make_gutter_pair(
            left_gutter,
            left_sign,
            left_is_hunk,
            left_is_expanded,
            left_is_fold,
        );
        let (rg, rgap) = make_gutter_pair(
            right_gutter,
            right_sign,
            right_is_hunk,
            right_is_expanded,
            right_is_fold,
        );
        left_gutter_items.push(lg);
        left_gap_items.push(lgap);
        right_gutter_items.push(rg);
        right_gap_items.push(rgap);

        left_items.push(left_item);
        right_items.push(right_item);
    }

    let half_w = content_area.width.saturating_sub(1) / 2;
    let cols = Layout::horizontal([
        Constraint::Length(half_w),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(content_area);

    // Render vertical separator between panels
    let sep_area = cols[1];
    let sep_items: Vec<ListItem> = (0..sep_area.height)
        .map(|_| {
            ListItem::new(Line::from(Span::styled(
                "│",
                Style::default().fg(fg_panel_separator()),
            )))
        })
        .collect();
    frame.render_widget(List::new(sep_items), sep_area);

    // Pad gutter and gap items to match
    while left_gutter_items.len() < left_items.len() {
        left_gutter_items.push(ListItem::new(Span::raw(" ")));
        left_gap_items.push(ListItem::new(Span::raw(" ")));
    }
    while right_gutter_items.len() < right_items.len() {
        right_gutter_items.push(ListItem::new(Span::raw(" ")));
        right_gap_items.push(ListItem::new(Span::raw(" ")));
    }

    if ln_width > 0 {
        let ln_w = ln_width as u16;
        let left_sub = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(1), // gap between gutter and line numbers
            Constraint::Length(ln_w),
            Constraint::Min(0),
        ])
        .split(cols[0]);
        let right_sub = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Length(1), // gap between gutter and line numbers
            Constraint::Length(ln_w),
            Constraint::Min(0),
        ])
        .split(cols[2]);

        frame.render_widget(List::new(left_gutter_items), left_sub[0]);
        frame.render_widget(List::new(left_gap_items), left_sub[1]);
        frame.render_widget(List::new(left_ln_items), left_sub[2]);
        frame.render_widget(List::new(left_items), left_sub[3]);
        frame.render_widget(List::new(right_gutter_items), right_sub[0]);
        frame.render_widget(List::new(right_gap_items), right_sub[1]);
        frame.render_widget(List::new(right_ln_items), right_sub[2]);
        frame.render_widget(List::new(right_items), right_sub[3]);
    } else {
        let left_sub =
            Layout::horizontal([Constraint::Length(1), Constraint::Min(0)]).split(cols[0]);
        let right_sub =
            Layout::horizontal([Constraint::Length(1), Constraint::Min(0)]).split(cols[2]);

        frame.render_widget(List::new(left_gutter_items), left_sub[0]);
        frame.render_widget(List::new(left_items), left_sub[1]);
        frame.render_widget(List::new(right_gutter_items), right_sub[0]);
        frame.render_widget(List::new(right_items), right_sub[1]);
    }

    // Sticky hunk header: overlay the function name at the top when the header scrolled off
    let top_row_is_hunk_header = visible_rows
        .first()
        .is_some_and(|r| matches!(&r.left, SideCell::HunkHeader(_, _, _, _)));
    let cursor_on_top_row = focused && cursor == scroll;
    if !top_row_is_hunk_header
        && !cursor_on_top_row
        && let Some(display_name) = sticky_hunk_header_indexed(all_rows, hunk_header_rows, scroll)
    {
        let sticky_bg = crate::ui::theme::surface_sticky();
        let sticky_line = Line::from(vec![
            Span::styled(
                " ↳ ",
                Style::default().fg(crate::ui::theme::cyan()).bg(sticky_bg),
            ),
            Span::styled(
                display_name.to_string(),
                Style::default()
                    .fg(super::syntax::fg_hunk_func())
                    .bg(sticky_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        let sticky_style = Style::default().bg(sticky_bg);
        let sticky_area = ratatui::layout::Rect {
            x: content_area.x,
            y: content_area.y,
            width: content_area.width,
            height: 1,
        };
        frame.render_widget(Paragraph::new(sticky_line).style(sticky_style), sticky_area);
    }
    any_right_overflow
}

pub(super) fn draw_side_by_side(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    super::markdown::set_mermaid_width(area.width);
    let focused = app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused();
    let border_style = review_border(focused);

    let files = app.diff_files();
    if app.diff_file_index() >= files.len() {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(border_style);
        frame.render_widget(block, area);
        return;
    }
    let file = &files[app.diff_file_index()];
    let syntax = find_syntax(&file.path, app.syntax_set());
    let file_index = app.diff_file_index();

    // Pipeline Stage 1+2: preprocess + annotate (cached)
    let show_comments = app.show_line_comments();
    let review_mode = app.review_mode();
    let threads_slice: &[CommentThread] = if show_comments {
        app.diff_comments()
            .get(&file.path)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    } else {
        &[]
    };
    let pending_slice: &[PendingReviewComment] = if review_mode {
        app.pending_review_comments()
    } else {
        &[]
    };

    // Build line sets for hidden comment indicators
    let hidden_comment_lines: Option<(HashSet<u64>, HashSet<u64>)> = if !show_comments {
        app.diff_comments().get(&file.path).and_then(|threads| {
            let mut old_lines = HashSet::new();
            let mut new_lines = HashSet::new();
            for t in threads.iter() {
                if let Some(line) = t.line {
                    if t.side == "RIGHT" {
                        new_lines.insert(line);
                    } else {
                        old_lines.insert(line);
                    }
                } else if t.side == "LEFT"
                    && let Some(orig) = t.original_line
                {
                    old_lines.insert(orig);
                }
            }
            if old_lines.is_empty() && new_lines.is_empty() {
                None
            } else {
                Some((old_lines, new_lines))
            }
        })
    } else {
        None
    };

    let render_loading_panel = |frame: &mut Frame| {
        let title_path = display_file_path(file, false);
        let unresolved_comments = unresolved_comment_count_for_file(
            app.diff_comments(),
            &file.path,
            file.previous_path.as_deref(),
            app.hide_resolved_comments(),
        );
        let ci_annotations = ci_annotation_count_for_file(
            app.ci_annotation_map(),
            &file.path,
            file.previous_path.as_deref(),
        );
        let title_line = diff_file_title_line(
            DiffFileTitleMeta {
                path: &title_path,
                viewed: file.viewed,
                added: file.added,
                removed: file.removed,
                status: &file.status,
                unresolved_comments,
                ci_annotations,
                search_label: None,
            },
            area.width.saturating_sub(2) as usize,
        );
        let diff_search_active =
            app.is_diff_search_editing() || !app.diff_search_query().is_empty();
        super::panel::ReviewPanel {
            title: None,
            footer: None,
            border_style,
            header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
            subheader: app_diff_context_bar(app, area.width.saturating_sub(2) as usize)
                .map(|line| (line, Style::default())),
            search: diff_search_active.then(|| diff_search_line(app)),
        }
        .render(frame, area);
    };

    let (annotated, hunk_breadcrumbs) = if app.is_annotation_computing(file_index) {
        render_loading_panel(frame);
        // The global footer reports this non-blocking computation.
        return;
    } else {
        let Some(bundle) = app.get_or_compute_cached_annotation_bundle(file_index) else {
            render_loading_panel(frame);
            return;
        };
        bundle
    };

    let show_ws = app.show_whitespace();
    let file_highlights: Arc<super::syntax::FileHighlights> =
        if let Some(cached) = app.get_cached_file_highlights(file_index) {
            cached
        } else if !focused {
            Arc::new(Vec::new())
        } else {
            let source = app.file_source_for_highlight(&file.path);
            let hl = precompute_file_highlights_with_source(
                &annotated,
                syntax,
                app.syntax_set(),
                app.theme(),
                source.as_deref(),
            );
            let hl = Arc::new(hl);
            app.set_cached_file_highlights(file_index, Arc::clone(&hl));
            hl
        };

    let diff_query = app.diff_search_query().to_lowercase();
    let has_search = !diff_query.is_empty();
    let focus_match_idx = app.diff_search_match_idx();
    let diff_search_active = app.is_diff_search_editing() || has_search;

    let match_count: usize = if has_search {
        annotated
            .lines
            .iter()
            .filter(|al| {
                al.kind != AnnotatedLineKind::HunkHeader
                    && contains_case_insensitive_lower(&al.content, &diff_query)
            })
            .count()
    } else {
        0
    };

    let search_label = if has_search {
        Some(if let Some(idx) = focus_match_idx {
            format!("({}/{match_count} matches)", idx + 1)
        } else {
            format!("({match_count} matches)")
        })
    } else {
        None
    };
    let title_path = display_file_path(file, false);
    let unresolved_comments = unresolved_comment_count_for_file(
        app.diff_comments(),
        &file.path,
        file.previous_path.as_deref(),
        app.hide_resolved_comments(),
    );
    let ci_annotations = ci_annotation_count_for_file(
        app.ci_annotation_map(),
        &file.path,
        file.previous_path.as_deref(),
    );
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
    let content_area = super::panel::ReviewPanel {
        title: None,
        footer: None,
        border_style,
        header: Some((title_line, Style::default().bg(bg_diff_file_header()))),
        subheader: app_diff_context_bar(app, area.width.saturating_sub(2) as usize)
            .map(|line| (line, Style::default())),
        search: diff_search_active.then(|| diff_search_line(app)),
    }
    .render(frame, area)
    .content;

    let comment_wrap_width = side_code_column_width(area.width, file.max_line());
    let code_wrap_width = side_code_wrap_width(area.width, file.max_line(), app.diff_wrap_lines());
    let cached_layout =
        cached_side_layout(&annotated, &hunk_breadcrumbs, area.width, code_wrap_width);
    let pre_sbs_vis_h = content_area.height as usize;
    let (all_rows, diff_idx_map, overview_markers, hunk_header_rows) =
        if let Some((rows, maps, diff_idx_map, overview_markers, hunk_header_rows)) = cached_layout
        {
            app.restore_diff_cursor_maps(&maps);
            (rows, diff_idx_map, overview_markers, hunk_header_rows)
        } else {
            let diff_idx_map = Arc::new(build_diff_idx_map(&annotated));
            let (rows, _) = build_side_by_side_from_annotated_with_wrap(
                &annotated,
                threads_slice,
                pending_slice,
                0,
                usize::MAX,
                app,
                &hunk_breadcrumbs,
                comment_wrap_width,
                code_wrap_width,
            );
            let rows = Arc::new(rows);
            let (overview_markers, hunk_header_rows) = store_side_layout(
                Arc::clone(&annotated),
                Arc::clone(&hunk_breadcrumbs),
                area.width,
                code_wrap_width,
                Arc::clone(&rows),
                app.diff_cursor_maps(),
                Arc::clone(&diff_idx_map),
            );
            (rows, diff_idx_map, overview_markers, hunk_header_rows)
        };
    let total_lines = all_rows.len();
    app.set_cached_sbs_total_for_width(area.width, total_lines);
    let scroll = app
        .diff_scroll()
        .min(total_lines.saturating_sub(pre_sbs_vis_h));
    let any_right_overflow = render_side_rows(
        frame,
        SideRowsView {
            file,
            file_index,
            syntax,
            syntax_context: app,
            all_rows: &all_rows,
            hunk_header_rows: &hunk_header_rows,
            diff_idx_map: &diff_idx_map,
            file_highlights: &file_highlights,
            hidden_comment_lines: hidden_comment_lines.as_ref(),
            diff_query: &diff_query,
            has_search,
            focus_match_idx,
            focused,
            show_ws,
            scroll,
            cursor: app.diff_cursor(),
            h_scroll: app.diff_h_scroll(),
            code_wrap_width,
            line_length_indicator: app.line_length_indicator(),
            selection_anchor: app.comment_selection_anchor(),
            moved_code: app.moved_code(),
        },
        content_area,
    );

    crate::ui::scrollbar::render_diff_overview_scrollbar(
        frame,
        area,
        total_lines,
        pre_sbs_vis_h,
        scroll,
        focused,
        &overview_markers,
    );
    if code_wrap_width.is_none() {
        crate::ui::scrollbar::render_horizontal_scroll_indicators(
            frame,
            area,
            app.diff_h_scroll(),
            any_right_overflow,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_layout_cache_reuses_diff_index_for_the_same_annotation() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let annotated = Arc::new(AnnotatedDiff {
            lines: Vec::new(),
            paired_blocks: Vec::new(),
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        });
        let breadcrumbs = Arc::new(Vec::new());
        let diff_idx_map = Arc::new(HashMap::from([(7, 0)]));
        store_side_layout(
            Arc::clone(&annotated),
            Arc::clone(&breadcrumbs),
            120,
            None,
            Arc::new(Vec::new()),
            app.diff_cursor_maps(),
            Arc::clone(&diff_idx_map),
        );

        let (_, _, cached_index, _, _) =
            cached_side_layout(&annotated, &breadcrumbs, 120, None).unwrap();
        assert!(Arc::ptr_eq(&cached_index, &diff_idx_map));
        assert!(cached_side_layout(&annotated, &breadcrumbs, 80, None).is_none());
        assert!(cached_side_layout(&annotated, &breadcrumbs, 120, Some(40)).is_none());
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    #[ignore = "manual side-by-side index timing"]
    fn benchmark_diff_idx_map_per_redraw() {
        use std::hint::black_box;
        use std::time::Instant;

        let annotated = AnnotatedDiff {
            lines: (0..20_000)
                .map(|diff_idx| AnnotatedLine {
                    diff_idx,
                    old_line: Some(diff_idx as u64 + 1),
                    new_line: Some(diff_idx as u64 + 1),
                    kind: AnnotatedLineKind::Context,
                    content: "context line".into(),
                    paired_content: None,
                    is_moved: false,
                    ci_annotations: Vec::new(),
                    importance: LineImportance::High,
                    is_indent_only: false,
                    is_adaptive_hidden: false,
                    is_reformat_significant: false,
                    is_substitution: false,
                })
                .collect(),
            paired_blocks: Vec::new(),
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        };
        let mut samples = Vec::new();
        for _ in 0..9 {
            let started = Instant::now();
            for _ in 0..100 {
                black_box(build_diff_idx_map(black_box(&annotated)));
            }
            samples.push(started.elapsed().as_secs_f64() / 100.0);
        }
        samples.sort_by(f64::total_cmp);
        println!("20k lines: {:.3} ms/index", samples[4] * 1000.0);

        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let annotated = Arc::new(annotated);
        let breadcrumbs = Arc::new(Vec::new());
        let diff_idx_map = Arc::new(build_diff_idx_map(&annotated));
        store_side_layout(
            Arc::clone(&annotated),
            Arc::clone(&breadcrumbs),
            120,
            None,
            Arc::new(Vec::new()),
            app.diff_cursor_maps(),
            diff_idx_map,
        );
        let mut samples = Vec::new();
        for _ in 0..9 {
            let started = Instant::now();
            for _ in 0..100_000 {
                black_box(cached_side_layout(
                    black_box(&annotated),
                    black_box(&breadcrumbs),
                    120,
                    None,
                ));
            }
            samples.push(started.elapsed().as_secs_f64() / 100_000.0);
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "20k lines: {:.3} µs/cached layout",
            samples[4] * 1_000_000.0
        );
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_layout_source_reuses_only_the_same_annotation_and_width() {
        let annotated = Arc::new(());
        let same = Arc::clone(&annotated);
        let other = Arc::new(());
        let source = SideLayoutSource::new(annotated, 120);

        assert!(source.matches(&same, 120));
        assert!(!source.matches(&same, 80));
        assert!(!source.matches(&other, 120));
    }

    #[test]
    fn indent_fold_placeholder_is_addressable_by_its_cursor_row() {
        let mut map = HashMap::new();

        record_indent_fold(&mut map, 7, 2, 41);

        assert_eq!(map.get(&7), Some(&(2, 41)));
    }

    #[test]
    fn expanded_context_row_is_visible_on_both_sides_with_matching_line_numbers() {
        let row = expanded_context_row("hidden line", 703, 707);

        assert!(matches!(row.left, SideCell::ExpandedContext(ref line) if line == "hidden line"));
        assert!(matches!(row.right, SideCell::ExpandedContext(ref line) if line == "hidden line"));
        assert_eq!(row.left_line_no, Some(703));
        assert_eq!(row.right_line_no, Some(707));
    }

    #[test]
    fn expanded_context_row_replaces_tabs_with_spaces() {
        let row = expanded_context_row("\t\treturn nil, err", 12, 12);

        assert!(
            matches!(row.left, SideCell::ExpandedContext(ref line) if line == "        return nil, err")
        );
        assert!(
            matches!(row.right, SideCell::ExpandedContext(ref line) if line == "        return nil, err")
        );
    }

    #[test]
    fn sticky_hunk_uses_the_last_header_before_the_viewport() {
        let make_row = |left| SideBySideRow {
            left,
            right: SideCell::Empty,
            left_line_no: None,
            right_line_no: None,
            left_diff_idx: None,
            right_diff_idx: None,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        };
        let rows = vec![
            make_row(SideCell::HunkHeader(
                "@@ first".to_string(),
                Some("first_fn".to_string()),
                None,
                None,
            )),
            make_row(SideCell::Context("line".to_string())),
            make_row(SideCell::HunkHeader(
                "@@ second".to_string(),
                Some("second_fn".to_string()),
                None,
                None,
            )),
            make_row(SideCell::Context("line".to_string())),
        ];

        assert_eq!(sticky_hunk_header(&rows, 2), Some("first_fn"));
        assert_eq!(sticky_hunk_header(&rows, 4), Some("second_fn"));
    }
    use crate::types::ReviewComment;
    use std::collections::HashMap;

    fn make_thread(body: &str) -> CommentThread {
        CommentThread {
            node_id: "thread".to_string(),
            path: "src/lib.rs".to_string(),
            line: Some(10),
            original_line: None,
            side: "RIGHT".to_string(),
            comments: vec![ReviewComment {
                is_minimized: false,
                id: 1,
                node_id: "c1".to_string(),
                html_url: String::new(),
                review_id: None,
                author: "alice".to_string(),
                body: body.to_string(),
                created_at: "2026-03-06T00:00:00Z".to_string(),
                path: "src/lib.rs".to_string(),
                line: Some(10),
                original_line: None,
                side: "RIGHT".to_string(),
                reactions: HashMap::new(),
            }],
            is_resolved: false,
            is_outdated: false,
        }
    }

    fn make_pending(body: &str) -> PendingReviewComment {
        PendingReviewComment {
            id: 0,
            path: "src/lib.rs".to_string(),
            line: Some(10),
            side: "RIGHT".to_string(),
            body: body.to_string(),
            start_line: None,
            start_side: None,
            in_reply_to: None,
        }
    }

    #[test]
    fn cluster_header_row_renders_as_dual_header() {
        let row = cluster_header_row(" fn parse (2 hunks)");

        assert!(matches!(row.left, SideCell::Header(_)));
        assert!(matches!(row.right, SideCell::Header(_)));
        assert_eq!(row.left_line_no, None);
        assert_eq!(row.right_line_no, None);
    }

    #[test]
    fn fold_cell_uses_fold_background() {
        assert_eq!(
            side_cell_bg(&SideCell::Fold(" ⋯ 3 lines ⋯".into()), false),
            Some(bg_fold())
        );
    }

    #[test]
    fn signal_density_fold_row_marks_both_panels_as_collapsed() {
        let lines = [
            AnnotatedLine {
                diff_idx: 10,
                old_line: Some(12),
                new_line: None,
                kind: AnnotatedLineKind::Removed,
                content: "<Suspense>".into(),
                paired_content: None,
                is_moved: false,
                ci_annotations: Vec::new(),
                importance: LineImportance::Low,
                is_indent_only: false,
                is_adaptive_hidden: false,
                is_reformat_significant: false,
                is_substitution: false,
            },
            AnnotatedLine {
                diff_idx: 11,
                old_line: None,
                new_line: Some(12),
                kind: AnnotatedLineKind::Added,
                content: "<ClientOnly>".into(),
                paired_content: None,
                is_moved: false,
                ci_annotations: Vec::new(),
                importance: LineImportance::Low,
                is_indent_only: false,
                is_adaptive_hidden: false,
                is_reformat_significant: false,
                is_substitution: false,
            },
            AnnotatedLine {
                diff_idx: 12,
                old_line: Some(13),
                new_line: None,
                kind: AnnotatedLineKind::Removed,
                content: "</Suspense>".into(),
                paired_content: None,
                is_moved: false,
                ci_annotations: Vec::new(),
                importance: LineImportance::Low,
                is_indent_only: false,
                is_adaptive_hidden: false,
                is_reformat_significant: false,
                is_substitution: false,
            },
        ];

        let row = signal_density_fold_row(&lines[0], &lines);
        let expected = " ⋯ +1 -2 · zx expand · low-signal ⋯";

        assert!(matches!(row.left, SideCell::Fold(label) if label == expected));
        assert!(matches!(row.right, SideCell::Fold(label) if label == expected));
    }

    #[test]
    fn paired_row_publishes_comment_targets_for_both_sides() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let line = |diff_idx, old_line, new_line, kind, content: &str| AnnotatedLine {
            diff_idx,
            old_line,
            new_line,
            kind,
            content: content.into(),
            paired_content: None,
            is_moved: false,
            ci_annotations: Vec::new(),
            importance: LineImportance::High,
            is_indent_only: false,
            is_adaptive_hidden: false,
            is_reformat_significant: false,
            is_substitution: false,
        };
        let annotated = AnnotatedDiff {
            lines: vec![
                line(0, Some(7), None, AnnotatedLineKind::Removed, "before"),
                line(1, None, Some(7), AnnotatedLineKind::Added, "after"),
            ],
            paired_blocks: vec![crate::pipeline::types::PairedBlock {
                start: 0,
                removed_count: 1,
                added_count: 1,
                aligned_rows: Vec::new(),
            }],
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        };

        let input = SideLayoutInput {
            files: app.diff_files(),
            file_index: app.diff_file_index(),
            comments_version: app.comments_version(),
            syntax_ctx: (app.syntax_set(), app.theme()),
            ignore_whitespace: app.diff_ignore_whitespace(),
            expanded_ranges: app.expanded_ranges(),
            adaptive_fold_expanded: app.adaptive_fold_expanded(),
            density_mode: app.density_mode(),
            density_fold_expanded: app.density_fold_expanded(),
            indent_fold_expanded: app.indent_fold_expanded(),
            moved_code: app.moved_code(),
            comment_wrap_width: 80,
            code_wrap_width: None,
        };
        let (_, _, maps) =
            build_side_by_side_layout(&annotated, &[], &[], 0, usize::MAX, &input, &[]);
        assert!(matches!(
            &maps.comments[0],
            CommentTarget::Line { line: 7, side, .. } if side == "RIGHT"
        ));
        assert!(matches!(
            &maps.left_comments[0],
            CommentTarget::Line { line: 7, side, .. } if side == "LEFT"
        ));

        build_side_by_side_from_annotated(&annotated, &[], &[], 0, usize::MAX, &app, &[]);

        assert!(matches!(
            app.cursor_comment_target_at(0),
            CommentTarget::Line { line: 7, side, .. } if side == "RIGHT"
        ));
        assert!(matches!(
            app.cursor_left_comment_target_at(0),
            CommentTarget::Line { line: 7, side, .. } if side == "LEFT"
        ));
    }

    #[test]
    fn side_comment_row_count_matches_rendered_rows() {
        let thread = make_thread("this is a very long line that should diverge from wrap counting");
        let rendered = comment_side_rows(&thread, 0, None, 24).len();
        let counted = side_comment_row_count(&thread, 0, 24);
        assert_eq!(counted, rendered);
        assert!(
            rendered > 4,
            "long comment should wrap into multiple rows at width 24"
        );
    }

    #[test]
    fn side_comment_rows_include_reactions() {
        let mut thread = make_thread("body");
        thread.comments[0].reactions.insert("+1".to_string(), 1);

        let rows = comment_side_rows(&thread, 0, None, 40);
        let rendered = rows
            .iter()
            .filter_map(|row| match &row.right {
                SideCell::CommentLine(line, _) => Some(
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect::<String>();

        assert!(rendered.contains('\u{1f44d}'));
        assert!(rendered.contains('1'));
    }

    #[test]
    fn side_comment_reaction_targets_switch_to_reply_comment() {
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

        let targets = comment_side_reaction_targets(&thread, 0, None, 40);

        assert_eq!(targets.len(), comment_side_rows(&thread, 0, None, 40).len());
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
    fn side_comment_reply_targets_switch_to_reply_comment() {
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

        let targets = comment_side_reply_targets(&thread, 0, None, 40);

        assert_eq!(targets.len(), comment_side_rows(&thread, 0, None, 40).len());
        assert_eq!(targets[0], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[1], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[2], CommentTarget::Reply { comment_id: 1 });
        assert_eq!(targets[3], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[4], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[5], CommentTarget::Reply { comment_id: 2 });
        assert_eq!(targets[6], CommentTarget::Reply { comment_id: 1 });
    }

    #[test]
    fn side_pending_row_count_matches_rendered_rows() {
        let pending = make_pending("pending comment body that is intentionally very long");
        let rendered = pending_comment_side_rows(&pending, 0, None, 24).len();
        let counted = side_pending_row_count(&pending, 0, 24);
        assert_eq!(counted, rendered);
        assert!(
            rendered > 4,
            "long pending comment should wrap into multiple rows at width 24"
        );
    }

    #[test]
    fn draw_side_by_side_renders_file_header_while_annotation_is_computing() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let mut file = DiffFile::from_status("src/side.rs", "modified");
        file.added = 5;
        file.removed = 2;
        app.set_diff_files_for_test(vec![file]);
        app.request_bg_annotation(0);
        assert!(app.is_annotation_computing(0));

        let backend = TestBackend::new(80, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();

        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            rendered.contains("src/side.rs"),
            "expected file header to stay visible while annotation computes, got: {rendered:?}"
        );
    }

    #[test]
    fn side_comment_rows_preserve_callout_border_and_label_colors() {
        let important_fg = ratatui::style::Color::Rgb(130, 80, 223);
        let thread = make_thread("> [!IMPORTANT]\n> Review carefully");
        let rows = comment_side_rows(&thread, 0, None, 60);
        let app = crate::app::App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".to_string(),
            repo: "repo".to_string(),
        });
        let syntax = app.syntax_set().find_syntax_plain_text();
        let has_purple_important = rows.iter().any(|row| {
            let line = super::super::syntax::side_cell_to_line(
                &row.right, syntax, &app, 60, false, false, false, None, false,
            );
            line.spans.iter().any(|span| {
                span.content.contains("Important") && span.style.fg == Some(important_fg)
            })
        });
        assert!(
            has_purple_important,
            "side-by-side comment rows should preserve callout styling"
        );
    }

    #[test]
    fn side_pending_comment_icon_adapts_to_nerd_mode() {
        let pending = crate::types::PendingReviewComment {
            id: 1,
            path: "src/lib.rs".into(),
            line: Some(5),
            start_line: None,
            side: "RIGHT".into(),
            start_side: None,
            in_reply_to: None,
            body: "check".into(),
        };
        let row_text = |rows: &[SideBySideRow]| match &rows[1].right {
            SideCell::CommentLine(line, _) => line
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            _ => panic!("expected comment line"),
        };

        let unicode_rows = pending_comment_side_rows(&pending, 0, None, 60);
        assert_eq!(row_text(&unicode_rows), "│ ✏ You (pending)");

        let nerd_rows = crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            pending_comment_side_rows(&pending, 0, None, 60)
        });
        assert_eq!(row_text(&nerd_rows), "│ \u{ea73} You (pending)");
    }

    #[test]
    fn side_by_side_aligns_paired_lines_horizontally() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let hunks = vec![crate::types::DiffHunk {
            header: "@@ -10,1 +10,3 @@".into(),
            lines: vec![
                crate::types::DiffLine::Removed("    let result = compute_value(old_arg);".into()),
                crate::types::DiffLine::Added("    let prep = setup();".into()),
                crate::types::DiffLine::Added("    let extra = validate(&prep);".into()),
                crate::types::DiffLine::Added("    let result = compute_value(new_arg);".into()),
            ],
        }];
        let annotated = crate::pipeline::annotate::annotate_diff(
            &hunks,
            &MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "src/lib.rs",
            false,
            None,
        );
        let input = SideLayoutInput {
            files: app.diff_files(),
            file_index: app.diff_file_index(),
            comments_version: app.comments_version(),
            syntax_ctx: (app.syntax_set(), app.theme()),
            ignore_whitespace: app.diff_ignore_whitespace(),
            expanded_ranges: app.expanded_ranges(),
            adaptive_fold_expanded: app.adaptive_fold_expanded(),
            density_mode: app.density_mode(),
            density_fold_expanded: app.density_fold_expanded(),
            indent_fold_expanded: app.indent_fold_expanded(),
            moved_code: app.moved_code(),
            comment_wrap_width: 80,
            code_wrap_width: None,
        };
        let (rows, _, _) =
            build_side_by_side_layout(&annotated, &[], &[], 0, usize::MAX, &input, &[]);
        // Row 0 is HunkHeader, rows 1..=3 are the paired block
        assert_eq!(rows.len(), 4);
        assert!(matches!(rows[1].left, SideCell::Empty));
        assert!(matches!(&rows[1].right, SideCell::Added(s, None) if s.contains("setup()")));
        assert!(matches!(rows[2].left, SideCell::Empty));
        assert!(matches!(&rows[2].right, SideCell::Added(s, None) if s.contains("validate")));
        assert!(
            matches!(&rows[3].left, SideCell::Removed(s, Some(_)) if s.contains("old_arg")),
            "removed modified line should align with its paired added line"
        );
        assert!(
            matches!(&rows[3].right, SideCell::Added(s, Some(_)) if s.contains("new_arg")),
            "added modified line should align with its paired removed line"
        );
    }

    #[test]
    fn side_by_side_wrap_expands_long_lines_and_keeps_targets() {
        let app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let hunks = vec![crate::types::DiffHunk {
            header: "@@ -1,1 +1,1 @@".into(),
            lines: vec![
                crate::types::DiffLine::Removed("short".into()),
                crate::types::DiffLine::Added("abcdefghijklmnopqrstuvwxyz".into()),
            ],
        }];
        let annotated = crate::pipeline::annotate::annotate_diff(
            &hunks,
            &MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "src/lib.rs",
            false,
            None,
        );
        let input = SideLayoutInput {
            files: app.diff_files(),
            file_index: app.diff_file_index(),
            comments_version: app.comments_version(),
            syntax_ctx: (app.syntax_set(), app.theme()),
            ignore_whitespace: app.diff_ignore_whitespace(),
            expanded_ranges: app.expanded_ranges(),
            adaptive_fold_expanded: app.adaptive_fold_expanded(),
            density_mode: app.density_mode(),
            density_fold_expanded: app.density_fold_expanded(),
            indent_fold_expanded: app.indent_fold_expanded(),
            moved_code: app.moved_code(),
            comment_wrap_width: 80,
            code_wrap_width: Some(10),
        };
        let (rows, total, maps) =
            build_side_by_side_layout(&annotated, &[], &[], 0, usize::MAX, &input, &[]);
        // Row 0 is HunkHeader, rows 1..=3 are the 3 wrapped visual rows for 26 chars at width 10
        assert_eq!(total, 4);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].wrap_offset, 0);
        assert_eq!(rows[1].right_line_no, Some(1));
        assert_eq!(rows[2].wrap_offset, 1);
        assert_eq!(rows[2].right_line_no, None);
        assert_eq!(rows[3].wrap_offset, 2);
        assert_eq!(maps.comments[1], maps.comments[2]);
        assert_eq!(maps.comments[1], maps.comments[3]);
    }

    #[test]
    fn side_by_side_hunk_header_fits_code_column_and_connects_line_numbers() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let patch = "\
@@ -1,2 +1,2 @@ fn first_fn()
-a
+b
@@ -40,2 +40,2 @@ fn second_fn_with_long_name()
-old_val
+new_val";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);

        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let hunk2_y = (0..12)
            .find(|&y| {
                (0..100)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .contains("second_fn")
            })
            .expect("second hunk header should render");
        let left_half: String = (1..50)
            .map(|x| buf.cell((x, hunk2_y)).unwrap().symbol())
            .collect();
        assert!(
            left_half.contains("⋯ 38 lines ──"),
            "left hunk header gap label should not be clipped by line-number column width: {left_half:?}"
        );
        // Gutter + line number columns on hunk header row should carry bg_hunk_header.
        assert_eq!(
            buf.cell((1, hunk2_y)).unwrap().bg,
            super::super::syntax::bg_hunk_header()
        );
        assert_eq!(
            buf.cell((3, hunk2_y)).unwrap().bg,
            super::super::syntax::bg_hunk_header()
        );
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_by_side_range_selection_and_cursor_fill_full_row_and_line_numbers() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,3 +1,3 @@\n short\n \n-old\n+new",
            "modified",
        )]);
        app.set_diff_cursor_for_test(1);
        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        // Row 1 ("short") is at y=3: gutter cols on context cursor row must carry cursor_bg.
        assert_eq!(buf.cell((1, 3)).unwrap().bg, cursor_bg());
        assert_eq!(buf.cell((2, 3)).unwrap().bg, cursor_bg());

        // Start visual range selection across rows 1..=2 (short + blank).
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(' '),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.set_diff_cursor_for_test(2);
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        // Both sides' line numbers, gutters, and trailing empty space must have selection bg.
        assert_eq!(buf.cell((1, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((3, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((48, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((48, 4)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((98, 4)).unwrap().bg, bg_range_selection());
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_by_side_expanded_context_renders_with_expanded_surface_colors() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_patch(
            "src/lib.rs",
            "@@ -1,1 +1,1 @@\n head\n@@ -5,1 +5,1 @@\n tail",
            "modified",
        )]);
        app.set_expanded_range_for_test(0, 1, vec!["let expanded_marker = 1;".to_string()]);

        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let exp_y = (0..10)
            .find(|&y| {
                (0..100)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .contains("expanded_marker")
            })
            .expect("expanded context row should render");
        assert_eq!(
            buf.cell((48, exp_y)).unwrap().bg,
            crate::ui::theme::expanded_context_bg()
        );
        assert_eq!(
            buf.cell((3, exp_y)).unwrap().fg,
            crate::ui::theme::expanded_context_ln()
        );
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_by_side_sticky_header_renders_once_across_panel() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let patch = "@@ -1,6 +1,6 @@ fn unique_scope_title()\n-a1\n+b1\n c2\n c3\n c4\n c5\n c6";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        app.set_diff_scroll_for_test(1);
        app.set_diff_cursor_for_test(2);

        let mut terminal = Terminal::new(TestBackend::new(100, 7)).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let top_row: String = (1..99)
            .map(|x| buf.cell((x, 2)).unwrap().symbol())
            .collect();
        assert_eq!(
            top_row.matches("unique_scope_title()").count(),
            1,
            "sticky header should appear once across the panel, got: {top_row:?}"
        );
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_by_side_moved_marker_stays_continuous_when_scrolled_mid_block() {
        let make_row = |diff_idx: usize, line_no: u64| SideBySideRow {
            left: SideCell::Removed("moved".into(), None),
            right: SideCell::Empty,
            left_line_no: Some(line_no),
            right_line_no: None,
            left_diff_idx: Some(diff_idx),
            right_diff_idx: None,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        };
        let all_rows = vec![make_row(10, 100), make_row(11, 101), make_row(12, 102)];
        let partner = crate::moved::MovedPair {
            partner_file_index: 1,
            partner_diff_idx: 21,
            partner_line: 201,
        };
        assert_eq!(
            moved_row_marker(&all_rows, 1, 11, Some(101), &partner, false),
            "│"
        );
    }

    #[test]
    fn side_comment_markdown_code_block_targets_match_rendered_rows_and_wrap() {
        let thread = make_thread(
            "```rust\nlet x = 1;\n```\nthis is a long trailing comment sentence that should wrap inside a narrow side-by-side pane",
        );
        let wrap_width = 30;
        let rendered = comment_side_rows(&thread, 0, None, wrap_width);
        let reply_targets = comment_side_reply_targets(&thread, 0, None, wrap_width);
        let reaction_targets = comment_side_reaction_targets(&thread, 0, None, wrap_width);
        assert_eq!(
            reply_targets.len(),
            rendered.len(),
            "reply target count must match rendered markdown rows"
        );
        assert_eq!(
            reaction_targets.len(),
            rendered.len(),
            "reaction target count must match rendered markdown rows"
        );
        assert_eq!(
            side_cell_bg(&rendered[0].right, false),
            Some(bg_comment_card())
        );
        assert_eq!(side_cell_bg(&rendered[0].left, false), None);
        // Header bar should use fg_comment_bar, not bold header yellow.
        let SideCell::CommentLine(header_line, _) = &rendered[1].right else {
            panic!("expected comment header line");
        };
        assert_eq!(header_line.spans[0].style.fg, Some(fg_comment_bar()));
        assert_eq!(
            header_line.spans[2].style.fg,
            Some(crate::ui::theme::dark_gray())
        );
        // Body rows must wrap to stay within wrap_width.
        for row in &rendered[2..rendered.len() - 1] {
            if let SideCell::CommentLine(line, _) = &row.right {
                let w = super::super::helpers::line_display_width(line);
                assert!(
                    w <= wrap_width,
                    "comment row exceeded wrap width {wrap_width}: {w}"
                );
            }
        }
    }

    #[test]
    fn side_by_side_search_focus_stays_aligned_after_scrolling_past_paired_rows() {
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        // Paired rows combine Removed+Added (2 annotated lines -> 1 side-by-side row).
        let patch = "\
@@ -1,6 +1,6 @@
-needle_one
+needle_two
-needle_three
+needle_four
 ctx1
 ctx2
 ctx3
-needle_target
+other_line";
        app.set_diff_files_for_test(vec![DiffFile::from_patch("src/lib.rs", patch, "modified")]);
        // Search for "needle" and focus match index 4 ("needle_target" on row 6).
        // Matches: row1 left (0), row1 right (1), row2 left (2), row2 right (3), row6 left (4).
        app.set_review_screen_for_test(DiffFocus::DiffContent);
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('/'),
            crossterm::event::KeyModifiers::NONE,
        ));
        for ch in "needle".chars() {
            app.handle_key_for_test(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(ch),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        app.handle_key_for_test(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        for _ in 0..4 {
            app.handle_key_for_test(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('n'),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        // Scroll past the paired rows so scroll = 3.
        app.set_diff_scroll_for_test(3);
        let mut terminal = Terminal::new(TestBackend::new(100, 8)).unwrap();
        terminal
            .draw(|frame| draw_side_by_side(frame, &app, frame.area()))
            .unwrap();
        let buf = terminal.backend().buffer();
        let target_y = (0..8)
            .find(|&y| {
                (0..100)
                    .map(|x| buf.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
                    .contains("needle_target")
            })
            .expect("needle_target row should be visible");
        let has_focused_inline_bg = (0..50).any(|x| {
            buf.cell((x, target_y)).unwrap().bg == crate::ui::theme::search_inline_focused_bg()
        });
        assert!(
            has_focused_inline_bg,
            "needle_target should receive focused search highlight after scrolling past paired rows"
        );
        SIDE_LAYOUT_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn side_by_side_layout_maps_above_and_below_context_targets_and_renders_below_hunk() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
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
        let annotated = crate::pipeline::annotate::annotate_diff(
            &app.diff_files()[0].hunks,
            &MovedCodeMap::empty(),
            0,
            &[],
            &[],
            "src/lib.rs",
            false,
            None,
        );

        let input = SideLayoutInput {
            files: app.diff_files(),
            file_index: 0,
            comments_version: app.comments_version(),
            syntax_ctx: (app.syntax_set(), app.theme()),
            ignore_whitespace: false,
            expanded_ranges: app.expanded_ranges(),
            adaptive_fold_expanded: app.adaptive_fold_expanded(),
            density_mode: app.density_mode(),
            density_fold_expanded: app.density_fold_expanded(),
            indent_fold_expanded: app.indent_fold_expanded(),
            moved_code: app.moved_code(),
            code_wrap_width: None,
            comment_wrap_width: 60,
        };
        // Rows: 0=Hunk0, 1=line_20, 2=old/new_21, 3=line_22, 4=line_23, 5=HunkSep, 6=Hunk1, 7=line_60, 8=old/new_61, 9=line_62, 10=line_63.
        let (_, _, maps) =
            build_side_by_side_layout(&annotated, &[], &[], 0, usize::MAX, &input, &[]);
        assert_eq!(
            maps.context_expand.get(&0),
            Some(&ContextExpandTarget::above(0))
        );
        assert_eq!(
            maps.context_expand.get(&1),
            Some(&ContextExpandTarget::above(0))
        );
        assert_eq!(
            maps.context_expand.get(&4),
            Some(&ContextExpandTarget::below(0))
        );
        assert_eq!(
            maps.context_expand.get(&5),
            Some(&ContextExpandTarget::below(0))
        );
        assert_eq!(
            maps.context_expand.get(&6),
            Some(&ContextExpandTarget::above(1))
        );
        assert_eq!(
            maps.context_expand.get(&10),
            Some(&ContextExpandTarget::below(1))
        );

        // Expanding below hunk 0 renders expanded lines right after hunk 0 and reduces hunk 1 gap count.
        app.set_expanded_target_for_test(
            0,
            ContextExpandTarget::below(0),
            vec!["line_24".into(), "line_25".into()],
        );
        let input = SideLayoutInput {
            files: app.diff_files(),
            file_index: 0,
            comments_version: app.comments_version(),
            syntax_ctx: (app.syntax_set(), app.theme()),
            ignore_whitespace: false,
            expanded_ranges: app.expanded_ranges(),
            adaptive_fold_expanded: app.adaptive_fold_expanded(),
            density_mode: app.density_mode(),
            density_fold_expanded: app.density_fold_expanded(),
            indent_fold_expanded: app.indent_fold_expanded(),
            moved_code: app.moved_code(),
            code_wrap_width: None,
            comment_wrap_width: 60,
        };
        let (rows, _, maps) =
            build_side_by_side_layout(&annotated, &[], &[], 0, usize::MAX, &input, &[]);
        assert!(matches!(&rows[5].right, SideCell::ExpandedContext(s) if s == "line_24"));
        assert_eq!(rows[5].right_line_no, Some(24));
        assert!(matches!(&rows[6].right, SideCell::ExpandedContext(s) if s == "line_25"));
        assert_eq!(rows[6].right_line_no, Some(25));
        assert_eq!(
            maps.expanded_context.get(&5),
            Some(&ContextExpandTarget::below(0))
        );
        // Row 7 is HunkSep, row 8 is HunkHeader 1 with hidden gap 36 - 2 = 34.
        assert!(matches!(
            &rows[8].left,
            SideCell::HunkHeader(_, _, _, Some(34))
        ));
    }
}
