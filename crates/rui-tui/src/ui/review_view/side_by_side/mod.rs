mod comments;
mod connector;
mod layout;
mod render;

use comments::*;
pub(crate) use connector::SideRibbonMode;
#[cfg(test)]
pub(super) use layout::build_side_by_side_from_annotated;
use layout::*;
pub(super) use render::draw_side_by_side;

use super::{clusters, diff_shared, markdown, panel, syntax};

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
    fg_comment_header, fg_hunk_sep, fg_line_number, fg_pending_bar, fg_pending_body,
    fg_pending_border, fg_pending_header, find_syntax, precompute_file_highlights_with_source,
    review_border, side_cell_to_line,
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

fn side_code_column_width(panel_width: u16, max_line: u64, ribbon_mode: SideRibbonMode) -> usize {
    let inner_w = panel_width.saturating_sub(2);
    let connector_w = connector::connector_gutter_width(inner_w, ribbon_mode);
    let half_w = inner_w.saturating_sub(connector_w) / 2;
    let ln_w = if max_line == 0 {
        0
    } else {
        (max_line.to_string().len() + 1) as u16
    };
    let prefix = if ln_w > 0 { 2 + ln_w } else { 1 };
    (half_w.saturating_sub(prefix) as usize).max(1)
}

fn side_code_wrap_width(
    panel_width: u16,
    max_line: u64,
    wrap_lines: bool,
    ribbon_mode: SideRibbonMode,
) -> Option<usize> {
    wrap_lines.then(|| side_code_column_width(panel_width, max_line, ribbon_mode))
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
    ribbon_mode: SideRibbonMode,
    lockfile_raw_mode: bool,
    rows: Arc<Vec<SideBySideRow>>,
    maps: DiffCursorMaps,
    diff_idx_map: Arc<HashMap<usize, usize>>,
    overview_markers: OverviewMarkers,
    hunk_header_rows: Arc<Vec<usize>>,
    ribbons: Arc<connector::RibbonIndex>,
}

type CachedSideLayout = (
    Arc<Vec<SideBySideRow>>,
    DiffCursorMaps,
    Arc<HashMap<usize, usize>>,
    OverviewMarkers,
    Arc<Vec<usize>>,
    Arc<connector::RibbonIndex>,
);

thread_local! {
    static SIDE_LAYOUT_CACHE: RefCell<Option<SideLayoutCache>> = const { RefCell::new(None) };
}

fn cached_side_layout(
    annotated: &Arc<AnnotatedDiff>,
    breadcrumbs: &Arc<Vec<Option<String>>>,
    width: u16,
    code_wrap_width: Option<usize>,
    ribbon_mode: SideRibbonMode,
    lockfile_raw_mode: bool,
) -> Option<CachedSideLayout> {
    SIDE_LAYOUT_CACHE.with(|cache| {
        let cache = cache.borrow();
        let cache = cache.as_ref()?;
        if cache.source.matches(annotated, width)
            && Arc::ptr_eq(&cache.breadcrumbs, breadcrumbs)
            && cache.code_wrap_width == code_wrap_width
            && cache.ribbon_mode == ribbon_mode
            && cache.lockfile_raw_mode == lockfile_raw_mode
        {
            Some((
                Arc::clone(&cache.rows),
                cache.maps.clone(),
                Arc::clone(&cache.diff_idx_map),
                Arc::clone(&cache.overview_markers),
                Arc::clone(&cache.hunk_header_rows),
                Arc::clone(&cache.ribbons),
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

#[allow(clippy::too_many_arguments)]
fn store_side_layout(
    annotated: Arc<AnnotatedDiff>,
    breadcrumbs: Arc<Vec<Option<String>>>,
    width: u16,
    code_wrap_width: Option<usize>,
    ribbon_mode: SideRibbonMode,
    lockfile_raw_mode: bool,
    rows: Arc<Vec<SideBySideRow>>,
    maps: DiffCursorMaps,
    diff_idx_map: Arc<HashMap<usize, usize>>,
    moved_code: &MovedCodeMap,
    file_index: usize,
) -> (
    OverviewMarkers,
    Arc<Vec<usize>>,
    Arc<connector::RibbonIndex>,
) {
    let (overview_markers, hunk_header_rows) = build_side_layout_indices(&rows);
    let overview_markers = Arc::new(overview_markers);
    let hunk_header_rows = Arc::new(hunk_header_rows);
    let ribbons = Arc::new(connector::extract_ribbon_spans(
        &rows, moved_code, file_index,
    ));
    SIDE_LAYOUT_CACHE.with(|cache| {
        *cache.borrow_mut() = Some(SideLayoutCache {
            source: SideLayoutSource::new(annotated, width),
            breadcrumbs,
            code_wrap_width,
            ribbon_mode,
            lockfile_raw_mode,
            rows,
            maps,
            diff_idx_map,
            overview_markers: Arc::clone(&overview_markers),
            hunk_header_rows: Arc::clone(&hunk_header_rows),
            ribbons: Arc::clone(&ribbons),
        });
    });
    (overview_markers, hunk_header_rows, ribbons)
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
            SideRibbonMode::Cells,
            false,
            Arc::new(Vec::new()),
            app.diff_cursor_maps(),
            Arc::clone(&diff_idx_map),
            &MovedCodeMap::empty(),
            0,
        );

        let (_, _, cached_index, _, _, _) = cached_side_layout(
            &annotated,
            &breadcrumbs,
            120,
            None,
            SideRibbonMode::Cells,
            false,
        )
        .unwrap();
        assert!(Arc::ptr_eq(&cached_index, &diff_idx_map));
        assert!(
            cached_side_layout(
                &annotated,
                &breadcrumbs,
                80,
                None,
                SideRibbonMode::Cells,
                false
            )
            .is_none()
        );
        assert!(
            cached_side_layout(
                &annotated,
                &breadcrumbs,
                120,
                Some(40),
                SideRibbonMode::Cells,
                false,
            )
            .is_none()
        );
        assert!(
            cached_side_layout(
                &annotated,
                &breadcrumbs,
                120,
                None,
                SideRibbonMode::Classic,
                false,
            )
            .is_none()
        );
        assert!(
            cached_side_layout(
                &annotated,
                &breadcrumbs,
                120,
                None,
                SideRibbonMode::Cells,
                true
            )
            .is_none()
        );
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
            SideRibbonMode::Cells,
            false,
            Arc::new(Vec::new()),
            app.diff_cursor_maps(),
            diff_idx_map,
            &MovedCodeMap::empty(),
            0,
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
                    SideRibbonMode::Cells,
                    false,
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
                updated_at: String::new(),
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
            lockfile_raw_mode: false,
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
            lockfile_raw_mode: false,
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
            lockfile_raw_mode: false,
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
        // At width 100 (inner 98) with a 4-col connector gutter, the left pane spans x=1..=47.
        assert_eq!(buf.cell((1, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((3, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((47, 3)).unwrap().bg, bg_range_selection());
        assert_eq!(buf.cell((47, 4)).unwrap().bg, bg_range_selection());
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
            buf.cell((47, exp_y)).unwrap().bg,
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
            lockfile_raw_mode: false,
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
            lockfile_raw_mode: false,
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

    #[test]
    fn smart_lockfile_side_by_side_shows_delta_view_and_toggles_to_raw() {
        let patch = "\
@@ -1,6 +1,11 @@
 [[package]]
 name = \"serde\"
-version = \"1.0.197\"
+version = \"1.0.217\"
+
+[[package]]
+name = \"zstd\"
+version = \"0.13.2\"";
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![DiffFile::from_patch("Cargo.lock", patch, "modified")]);

        let (annotated, breadcrumbs) = app.get_or_compute_cached_annotation_bundle(0).unwrap();
        let input_smart = SideLayoutInput {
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
            comment_wrap_width: 60,
            code_wrap_width: None,
            lockfile_raw_mode: false,
        };
        let (smart_rows, _, _) = build_side_by_side_layout(
            &annotated,
            &[],
            &[],
            0,
            usize::MAX,
            &input_smart,
            &breadcrumbs,
        );
        assert!(
            smart_rows.iter().any(
                |r| matches!(&r.left, SideCell::Header(h) if h.contains("Upgraded / Changed (1)"))
            ),
            "expected Upgraded section header in smart view"
        );
        assert!(
            smart_rows.iter().any(|r| matches!(&r.right, SideCell::Added(s, Some(_)) if s.contains("serde") && s.contains("1.0.217") && s.contains("[patch]"))),
            "expected serde patch upgrade row with paired content"
        );
        assert!(
            smart_rows.iter().any(|r| matches!(&r.left, SideCell::Empty) && matches!(&r.right, SideCell::Added(s, None) if s.contains("zstd") && s.contains("[+new]"))),
            "expected zstd added row"
        );
        assert!(
            !smart_rows
                .iter()
                .any(|r| matches!(&r.left, SideCell::Context(s) if s.contains("[[package]]"))),
            "raw lockfile lines should be hidden in smart mode"
        );

        let input_raw = SideLayoutInput {
            lockfile_raw_mode: true,
            ..input_smart
        };
        let (raw_rows, _, _) = build_side_by_side_layout(
            &annotated,
            &[],
            &[],
            0,
            usize::MAX,
            &input_raw,
            &breadcrumbs,
        );
        assert!(
            raw_rows
                .iter()
                .any(|r| matches!(&r.left, SideCell::Header(h) if h.contains("vx smart"))),
            "expected raw mode hint header"
        );
        assert!(
            raw_rows
                .iter()
                .any(|r| matches!(&r.left, SideCell::Context(s) if s.contains("[[package]]"))),
            "raw lockfile lines should appear in raw mode"
        );
    }
}
