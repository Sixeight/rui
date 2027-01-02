//! Lightweight cell-based connector gutter for side-by-side diffs.
//!
//! Draws smooth change bridges (Modified, Added, Removed) and same-file
//! moved-with-edits cross-routes using pure terminal cells — Powerline
//! diagonal wedges when Nerd Font icons are active, or crisp Unicode
//! block/box-drawing glyphs otherwise — with zero image encoding overhead.

use std::collections::{HashMap, HashSet};

use ratatui::{buffer::Buffer, layout::Rect, style::Style};

use crate::moved::MovedCodeMap;
use crate::ui::icons::IconMode;

use super::{SideBySideRow, SideCell};

// Powerline Extra diagonal wedges (Nerd Fonts).
const WEDGE_LOWER_LEFT: &str = "\u{e0b8}"; //  ◣
const WEDGE_LOWER_RIGHT: &str = "\u{e0ba}"; //  ◢
const WEDGE_UPPER_LEFT: &str = "\u{e0bc}"; //  ◤
const WEDGE_UPPER_RIGHT: &str = "\u{e0be}"; //  ◥

/// User-selectable connector style for the side-by-side middle gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum SideRibbonMode {
    /// Lightweight 3-column cell connector (Powerline wedges or Unicode glyphs).
    #[default]
    Cells,
    /// Classic 1-column `│` panel separator.
    Classic,
}

impl SideRibbonMode {
    pub(crate) const fn toggle(self) -> Self {
        match self {
            Self::Cells => Self::Classic,
            Self::Classic => Self::Cells,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Cells => "on",
            Self::Classic => "off",
        }
    }
}

/// Visual classification of a connector ribbon bridging left and right rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RibbonKind {
    Modified,
    Added,
    Removed,
    Moved,
}

/// Row-space geometry of one ribbon in `all_rows` coordinates.
///
/// Half-open intervals `[start, end)` represent row spans; `start == end`
/// denotes a zero-height anchor (used for pure additions on the left side and
/// pure deletions on the right side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct RibbonSpan {
    pub(super) kind: RibbonKind,
    pub(super) left_start: usize,
    pub(super) left_end: usize,
    pub(super) right_start: usize,
    pub(super) right_end: usize,
}

impl RibbonSpan {
    fn min_row(self) -> usize {
        self.left_start.min(self.right_start)
    }

    fn max_row(self) -> usize {
        let min_row = self.min_row();
        self.left_end.max(self.right_end).max(min_row + 1)
    }

    fn intersects_viewport(self, scroll: usize, visible_rows: usize) -> bool {
        if visible_rows == 0 {
            return false;
        }
        let vis_end = scroll.saturating_add(visible_rows);
        self.max_row() > scroll && self.min_row() < vis_end
    }
}

/// Pre-partitioned ribbon index built once per layout so per-frame rendering
/// visits only visible spans in O(log R + V) time.
#[derive(Debug, Default)]
pub(super) struct RibbonIndex {
    /// Non-overlapping normal hunk ribbons sorted in ascending row order.
    pub(super) normal: Vec<RibbonSpan>,
    /// Same-file moved-with-edits cross-ribbons (drawn on top of normal ribbons).
    pub(super) moved: Vec<RibbonSpan>,
}

/// Adaptive width (in terminal cells) of the middle connector gutter.
pub(super) fn connector_gutter_width(content_width: u16, mode: SideRibbonMode) -> u16 {
    if mode == SideRibbonMode::Classic || content_width < 64 {
        1
    } else {
        3
    }
}

/// Extract connector ribbons for normal hunks and same-file moved blocks.
///
/// Computed once when the side-by-side layout is built and cached across frames.
pub(super) fn extract_ribbon_spans(
    rows: &[SideBySideRow],
    moved_code: &MovedCodeMap,
    file_index: usize,
) -> RibbonIndex {
    let mut normal = Vec::new();
    let mut moved = Vec::new();
    let mut moved_left_rows: HashSet<usize> = HashSet::new();
    let mut moved_right_rows: HashSet<usize> = HashSet::new();

    // 1. Collect same-file moved-block cross-ribbons (including moved-with-edits).
    if !moved_code.is_empty() {
        let mut left_by_old_line: HashMap<u64, usize> = HashMap::new();
        let mut right_by_new_line: HashMap<u64, usize> = HashMap::new();
        for (idx, row) in rows.iter().enumerate() {
            if matches!(row.left, SideCell::Removed(_, _))
                && let Some(ln) = row.left_line_no
            {
                left_by_old_line.entry(ln).or_insert(idx);
            }
            if matches!(row.right, SideCell::Added(_, _))
                && let Some(ln) = row.right_line_no
            {
                right_by_new_line.entry(ln).or_insert(idx);
            }
        }

        let mut seen_moved_starts: HashSet<(usize, usize)> = HashSet::new();
        for (row_idx, row) in rows.iter().enumerate() {
            if row.wrap_offset > 0 || !matches!(row.left, SideCell::Removed(_, _)) {
                continue;
            }
            let Some(diff_idx) = row.left_diff_idx else {
                continue;
            };
            let Some(block) = moved_code.block(file_index, diff_idx) else {
                continue;
            };
            if block.partner_file_index != file_index {
                continue;
            }
            let Some(partner) = moved_code.partner(file_index, diff_idx) else {
                continue;
            };
            if partner.partner_file_index != file_index {
                continue;
            }
            let Some(reverse) = moved_code.block(file_index, partner.partner_diff_idx) else {
                continue;
            };

            let left_range = span_for_line_range(
                rows,
                reverse.partner_start_line,
                reverse.partner_end_line,
                false,
                &left_by_old_line,
            )
            .unwrap_or((row_idx, row_idx + 1));
            let Some(right_range) = span_for_line_range(
                rows,
                block.partner_start_line,
                block.partner_end_line,
                true,
                &right_by_new_line,
            ) else {
                continue;
            };

            if !seen_moved_starts.insert((left_range.0, right_range.0)) {
                continue;
            }

            for r in left_range.0..left_range.1 {
                moved_left_rows.insert(r);
            }
            for r in right_range.0..right_range.1 {
                moved_right_rows.insert(r);
            }

            moved.push(RibbonSpan {
                kind: RibbonKind::Moved,
                left_start: left_range.0,
                left_end: left_range.1,
                right_start: right_range.0,
                right_end: right_range.1,
            });
        }
    }

    // 2. Collect contiguous non-moved change blocks (Modified / Added / Removed).
    let mut idx = 0;
    while idx < rows.len() {
        let row = &rows[idx];
        let left_change =
            matches!(row.left, SideCell::Removed(_, _)) && !moved_left_rows.contains(&idx);
        let right_change =
            matches!(row.right, SideCell::Added(_, _)) && !moved_right_rows.contains(&idx);
        if !left_change && !right_change {
            idx += 1;
            continue;
        }

        let mut left_min: Option<usize> = None;
        let mut left_max: usize = 0;
        let mut right_min: Option<usize> = None;
        let mut right_max: usize = 0;

        while idx < rows.len() {
            let r = &rows[idx];
            let l_is_rem =
                matches!(r.left, SideCell::Removed(_, _)) && !moved_left_rows.contains(&idx);
            let r_is_add =
                matches!(r.right, SideCell::Added(_, _)) && !moved_right_rows.contains(&idx);
            if !l_is_rem && !r_is_add {
                break;
            }
            if l_is_rem {
                left_min.get_or_insert(idx);
                left_max = idx + 1;
            }
            if r_is_add {
                right_min.get_or_insert(idx);
                right_max = idx + 1;
            }
            idx += 1;
        }

        match (left_min, right_min) {
            (Some(ls), Some(rs)) => normal.push(RibbonSpan {
                kind: RibbonKind::Modified,
                left_start: ls,
                left_end: left_max,
                right_start: rs,
                right_end: right_max,
            }),
            (None, Some(rs)) => normal.push(RibbonSpan {
                kind: RibbonKind::Added,
                left_start: rs,
                left_end: rs,
                right_start: rs,
                right_end: right_max,
            }),
            (Some(ls), None) => normal.push(RibbonSpan {
                kind: RibbonKind::Removed,
                left_start: ls,
                left_end: left_max,
                right_start: ls,
                right_end: ls,
            }),
            (None, None) => {}
        }
    }

    RibbonIndex { normal, moved }
}

fn span_for_line_range(
    rows: &[SideBySideRow],
    start_line: u64,
    end_line: u64,
    is_right: bool,
    line_lookup: &HashMap<u64, usize>,
) -> Option<(usize, usize)> {
    let mut min_row: Option<usize> = None;
    let mut max_row: usize = 0;

    if let Some(&first_row) = line_lookup.get(&start_line) {
        min_row = Some(first_row);
        max_row = first_row + 1;
    }
    if let Some(&last_row) = line_lookup.get(&end_line) {
        min_row = Some(min_row.map_or(last_row, |m| m.min(last_row)));
        max_row = max_row.max(last_row + 1);
    }

    if min_row.is_none() {
        for (idx, row) in rows.iter().enumerate() {
            let (is_change, ln) = if is_right {
                (
                    matches!(row.right, SideCell::Added(_, _)),
                    row.right_line_no,
                )
            } else {
                (
                    matches!(row.left, SideCell::Removed(_, _)),
                    row.left_line_no,
                )
            };
            if is_change
                && let Some(n) = ln
                && n >= start_line
                && n <= end_line
            {
                min_row.get_or_insert(idx);
                max_row = idx + 1;
            }
        }
    }

    // Include any wrapped continuation rows belonging to the last row in the range.
    while max_row < rows.len() && rows[max_row].wrap_offset > 0 {
        let is_change = if is_right {
            matches!(rows[max_row].right, SideCell::Added(_, _))
        } else {
            matches!(rows[max_row].left, SideCell::Removed(_, _))
        };
        if !is_change {
            break;
        }
        max_row += 1;
    }

    min_row.map(|s| (s, max_row.max(s + 1)))
}

/// Render the middle connector gutter into `buffer` using pure terminal cells.
pub(super) fn render_connector_gutter(
    area: Rect,
    buffer: &mut Buffer,
    ribbons: &RibbonIndex,
    scroll: usize,
    mode: SideRibbonMode,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if area.width < 3 || mode == SideRibbonMode::Classic {
        render_classic_divider(area, buffer);
        return;
    }

    let rows = area.height as usize;
    let vis_end = scroll.saturating_add(rows);
    let sep_style = Style::default().fg(crate::ui::review_view::syntax::fg_panel_separator());
    let mid_col = area.width / 2;

    // Clean baseline divider.
    for y in area.y..area.bottom() {
        for col in 0..area.width {
            if let Some(cell) = buffer.cell_mut((area.x + col, y)) {
                if col == mid_col {
                    cell.set_symbol("│").set_style(sep_style);
                } else {
                    cell.set_symbol(" ").set_style(Style::default());
                }
            }
        }
    }

    let use_wedges = crate::ui::icons::mode() == IconMode::Nerd;

    // Normal ribbons are sorted and non-overlapping: binary-search to first visible.
    let first = ribbons.normal.partition_point(|r| r.max_row() <= scroll);
    for ribbon in &ribbons.normal[first..] {
        if ribbon.min_row() >= vis_end {
            break;
        }
        draw_cell_ribbon(area, buffer, *ribbon, scroll, use_wedges);
    }

    // Draw same-file moved-with-edits cross-ribbons on top.
    for ribbon in &ribbons.moved {
        if !ribbon.intersects_viewport(scroll, rows) {
            continue;
        }
        draw_cell_ribbon(area, buffer, *ribbon, scroll, use_wedges);
    }
}

fn render_classic_divider(area: Rect, buffer: &mut Buffer) {
    let style = Style::default().fg(crate::ui::review_view::syntax::fg_panel_separator());
    for y in area.y..area.bottom() {
        if let Some(cell) = buffer.cell_mut((area.x, y)) {
            cell.set_symbol("│").set_style(style);
        }
    }
}

fn draw_cell_ribbon(
    area: Rect,
    buffer: &mut Buffer,
    ribbon: RibbonSpan,
    scroll: usize,
    use_wedges: bool,
) {
    use crate::ui::review_view::syntax::{bg_added, bg_moved_added, bg_moved_removed, bg_removed};
    use crate::ui::theme;

    let rows = area.height as usize;
    let vis_end = scroll + rows;
    let left_x = area.x;
    let mid_x = area.x + 1;
    let right_x = area.x + area.width - 1;

    let set_cell = |buffer: &mut Buffer, x: u16, row: usize, sym: &str, style: Style| {
        if row >= scroll && row < vis_end {
            let y = area.y + (row - scroll) as u16;
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(sym).set_style(style);
            }
        }
    };

    match ribbon.kind {
        RibbonKind::Modified => {
            let rem_bg = bg_removed();
            let add_bg = bg_added();
            let rem_edge = Style::default().fg(theme::red()).bg(rem_bg);
            let add_edge = Style::default().fg(theme::green()).bg(add_bg);
            let shared_start = ribbon.left_start.max(ribbon.right_start);
            let shared_end = ribbon.left_end.min(ribbon.right_end);
            let span_start = ribbon.left_start.min(ribbon.right_start).max(scroll);
            let span_end = ribbon.left_end.max(ribbon.right_end).min(vis_end);

            for row in span_start..span_end {
                let in_left = row >= ribbon.left_start && row < ribbon.left_end;
                let in_right = row >= ribbon.right_start && row < ribbon.right_end;
                match (in_left, in_right) {
                    (true, true) => {
                        set_cell(buffer, left_x, row, " ", Style::default().bg(rem_bg));
                        if use_wedges {
                            set_cell(
                                buffer,
                                mid_x,
                                row,
                                WEDGE_UPPER_LEFT,
                                Style::default().fg(rem_bg).bg(add_bg),
                            );
                        } else {
                            set_cell(
                                buffer,
                                mid_x,
                                row,
                                "─",
                                Style::default().fg(theme::blue()).bg(add_bg),
                            );
                        }
                        set_cell(buffer, right_x, row, " ", Style::default().bg(add_bg));
                    }
                    (false, true) => {
                        set_cell(buffer, left_x, row, " ", Style::default());
                        if row == shared_end || (row + 1 == shared_start) {
                            let (sym, style) = if use_wedges {
                                let w = if row == shared_end {
                                    WEDGE_UPPER_RIGHT
                                } else {
                                    WEDGE_LOWER_RIGHT
                                };
                                (w, Style::default().fg(add_bg))
                            } else {
                                (
                                    if row == shared_end { "╰" } else { "╭" },
                                    Style::default().fg(theme::green()),
                                )
                            };
                            set_cell(buffer, mid_x, row, sym, style);
                        } else {
                            set_cell(buffer, mid_x, row, " ", Style::default());
                        }
                        set_cell(
                            buffer,
                            right_x,
                            row,
                            if use_wedges { " " } else { "▐" },
                            add_edge,
                        );
                    }
                    (true, false) => {
                        set_cell(
                            buffer,
                            left_x,
                            row,
                            if use_wedges { " " } else { "▌" },
                            rem_edge,
                        );
                        if row == shared_end || (row + 1 == shared_start) {
                            let (sym, style) = if use_wedges {
                                let w = if row == shared_end {
                                    WEDGE_UPPER_LEFT
                                } else {
                                    WEDGE_LOWER_LEFT
                                };
                                (w, Style::default().fg(rem_bg))
                            } else {
                                (
                                    if row == shared_end { "╯" } else { "╮" },
                                    Style::default().fg(theme::red()),
                                )
                            };
                            set_cell(buffer, mid_x, row, sym, style);
                        } else {
                            set_cell(buffer, mid_x, row, " ", Style::default());
                        }
                        set_cell(buffer, right_x, row, " ", Style::default());
                    }
                    (false, false) => {}
                }
            }
        }
        RibbonKind::Added => {
            let add_bg = bg_added();
            let green = Style::default().fg(theme::green());
            let right_style = Style::default().fg(theme::green()).bg(add_bg);
            let len = ribbon.right_end.saturating_sub(ribbon.right_start);
            for row in ribbon.right_start.max(scroll)..ribbon.right_end.min(vis_end) {
                let is_first = row == ribbon.right_start;
                let is_last = row + 1 == ribbon.right_end;
                set_cell(
                    buffer,
                    left_x,
                    row,
                    if is_first { "▸" } else { " " },
                    if is_first { green } else { Style::default() },
                );
                if use_wedges {
                    let mid_sym = if len == 1 || is_first {
                        WEDGE_UPPER_RIGHT
                    } else if is_last {
                        WEDGE_LOWER_RIGHT
                    } else {
                        " "
                    };
                    let mid_style = if mid_sym == " " {
                        Style::default()
                    } else {
                        Style::default().fg(add_bg)
                    };
                    set_cell(buffer, mid_x, row, mid_sym, mid_style);
                    set_cell(buffer, right_x, row, " ", right_style);
                } else {
                    let mid_sym = if len == 1 {
                        "─"
                    } else if is_first {
                        "╮"
                    } else if is_last {
                        "╰"
                    } else {
                        "│"
                    };
                    set_cell(buffer, mid_x, row, mid_sym, green);
                    set_cell(buffer, right_x, row, "▐", right_style);
                }
            }
        }
        RibbonKind::Removed => {
            let rem_bg = bg_removed();
            let red = Style::default().fg(theme::red());
            let left_style = Style::default().fg(theme::red()).bg(rem_bg);
            let len = ribbon.left_end.saturating_sub(ribbon.left_start);
            for row in ribbon.left_start.max(scroll)..ribbon.left_end.min(vis_end) {
                let is_first = row == ribbon.left_start;
                let is_last = row + 1 == ribbon.left_end;
                set_cell(
                    buffer,
                    right_x,
                    row,
                    if is_first { "◂" } else { " " },
                    if is_first { red } else { Style::default() },
                );
                if use_wedges {
                    let mid_sym = if len == 1 || is_first {
                        WEDGE_UPPER_LEFT
                    } else if is_last {
                        WEDGE_LOWER_LEFT
                    } else {
                        " "
                    };
                    let mid_style = if mid_sym == " " {
                        Style::default()
                    } else {
                        Style::default().fg(rem_bg)
                    };
                    set_cell(buffer, mid_x, row, mid_sym, mid_style);
                    set_cell(buffer, left_x, row, " ", left_style);
                } else {
                    let mid_sym = if len == 1 {
                        "─"
                    } else if is_first {
                        "╭"
                    } else if is_last {
                        "╯"
                    } else {
                        "│"
                    };
                    set_cell(buffer, mid_x, row, mid_sym, red);
                    set_cell(buffer, left_x, row, "▌", left_style);
                }
            }
        }
        RibbonKind::Moved => {
            let left_style = Style::default().fg(theme::magenta()).bg(bg_moved_removed());
            let right_style = Style::default().fg(theme::blue()).bg(bg_moved_added());
            let spine_style = Style::default().fg(theme::magenta());

            for row in ribbon.left_start.max(scroll)..ribbon.left_end.min(vis_end) {
                set_cell(buffer, left_x, row, "▌", left_style);
            }
            for row in ribbon.right_start.max(scroll)..ribbon.right_end.min(vis_end) {
                set_cell(buffer, right_x, row, "▐", right_style);
            }

            let left_anchor = if ribbon.left_start == ribbon.left_end {
                ribbon.left_start
            } else {
                (ribbon.left_start + ribbon.left_end - 1) / 2
            };
            let right_anchor = if ribbon.right_start == ribbon.right_end {
                ribbon.right_start
            } else {
                (ribbon.right_start + ribbon.right_end - 1) / 2
            };

            if left_anchor == right_anchor {
                set_cell(buffer, mid_x, left_anchor, "─", spine_style);
            } else {
                let going_down = right_anchor > left_anchor;
                let top = left_anchor.min(right_anchor);
                let bot = left_anchor.max(right_anchor);
                for row in top.max(scroll)..=bot.min(vis_end.saturating_sub(1)) {
                    let sym = if row == left_anchor {
                        if going_down { "╮" } else { "╯" }
                    } else if row == right_anchor {
                        if going_down { "╰" } else { "╭" }
                    } else {
                        "│"
                    };
                    set_cell(buffer, mid_x, row, sym, spine_style);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::types::LineImportance;
    use crate::types::DiffFile;

    fn make_row(
        left: SideCell,
        right: SideCell,
        left_line_no: Option<u64>,
        right_line_no: Option<u64>,
        left_diff_idx: Option<usize>,
        right_diff_idx: Option<usize>,
    ) -> SideBySideRow {
        SideBySideRow {
            left,
            right,
            left_line_no,
            right_line_no,
            left_diff_idx,
            right_diff_idx,
            left_importance: LineImportance::High,
            right_importance: LineImportance::High,
            left_reformat_significant: false,
            right_reformat_significant: false,
            wrap_offset: 0,
        }
    }

    #[test]
    fn extract_ribbon_spans_handles_unequal_modified_pure_add_and_pure_remove() {
        let rows = vec![
            make_row(
                SideCell::Context("ctx".into()),
                SideCell::Context("ctx".into()),
                Some(1),
                Some(1),
                Some(0),
                Some(0),
            ),
            make_row(
                SideCell::Removed("old".into(), Some("new1".into())),
                SideCell::Added("new1".into(), Some("old".into())),
                Some(2),
                Some(2),
                Some(1),
                Some(2),
            ),
            make_row(
                SideCell::Empty,
                SideCell::Added("new2".into(), None),
                None,
                Some(3),
                None,
                Some(3),
            ),
            make_row(
                SideCell::Empty,
                SideCell::Added("new3".into(), None),
                None,
                Some(4),
                None,
                Some(4),
            ),
            make_row(
                SideCell::Context("mid".into()),
                SideCell::Context("mid".into()),
                Some(3),
                Some(5),
                Some(5),
                Some(5),
            ),
            make_row(
                SideCell::Empty,
                SideCell::Added("a1".into(), None),
                None,
                Some(6),
                None,
                Some(6),
            ),
            make_row(
                SideCell::Empty,
                SideCell::Added("a2".into(), None),
                None,
                Some(7),
                None,
                Some(7),
            ),
            make_row(
                SideCell::Context("end".into()),
                SideCell::Context("end".into()),
                Some(4),
                Some(8),
                Some(8),
                Some(8),
            ),
            make_row(
                SideCell::Removed("gone".into(), None),
                SideCell::Empty,
                Some(5),
                None,
                Some(9),
                None,
            ),
        ];

        let spans = extract_ribbon_spans(&rows, &MovedCodeMap::empty(), 0);
        assert!(spans.moved.is_empty());
        assert_eq!(
            spans.normal,
            vec![
                RibbonSpan {
                    kind: RibbonKind::Modified,
                    left_start: 1,
                    left_end: 2,
                    right_start: 1,
                    right_end: 4,
                },
                RibbonSpan {
                    kind: RibbonKind::Added,
                    left_start: 5,
                    left_end: 5,
                    right_start: 5,
                    right_end: 7,
                },
                RibbonSpan {
                    kind: RibbonKind::Removed,
                    left_start: 8,
                    left_end: 9,
                    right_start: 8,
                    right_end: 8,
                },
            ]
        );
    }

    #[test]
    fn extract_ribbon_spans_connects_same_file_moved_with_edits_block_as_single_violet_ribbon() {
        let patch = "\
@@ -1,10 +1,10 @@
-fn moved_fn() {
-    let step_1 = alpha();
-    let step_2 = beta(16);
-    let step_3 = gamma();
-}
 fn stay_put() {
     keep();
 }
+fn moved_fn() {
+    let step_1 = alpha();
+    let step_2 = beta(24);
+    let step_3 = gamma();
+}";
        let files = [DiffFile::from_patch("src/renderer.rs", patch, "modified")];
        let moved = crate::moved::detect_moved_code(&files, 2);

        let mut rows = Vec::new();
        for item in crate::types::walk_diff(&files[0].hunks) {
            match item.kind {
                crate::types::DiffWalkKind::HunkHeader => {}
                crate::types::DiffWalkKind::Line(crate::types::DiffLine::Context(s)) => {
                    rows.push(make_row(
                        SideCell::Context(s.clone()),
                        SideCell::Context(s.clone()),
                        Some(item.old_line),
                        Some(item.new_line),
                        Some(item.diff_idx),
                        Some(item.diff_idx),
                    ));
                }
                crate::types::DiffWalkKind::Line(crate::types::DiffLine::Removed(s)) => {
                    rows.push(make_row(
                        SideCell::Removed(s.clone(), None),
                        SideCell::Empty,
                        Some(item.old_line),
                        None,
                        Some(item.diff_idx),
                        None,
                    ));
                }
                crate::types::DiffWalkKind::Line(crate::types::DiffLine::Added(s)) => {
                    rows.push(make_row(
                        SideCell::Empty,
                        SideCell::Added(s.clone(), None),
                        None,
                        Some(item.new_line),
                        None,
                        Some(item.diff_idx),
                    ));
                }
                crate::types::DiffWalkKind::Line(crate::types::DiffLine::Header(_)) => {}
            }
        }

        let spans = extract_ribbon_spans(&rows, &moved, 0);
        assert_eq!(spans.moved.len(), 1, "expected 1 cross-ribbon: {spans:?}");
        assert!(spans.moved[0].left_start < spans.moved[0].right_start);
    }

    #[test]
    fn cell_connector_draws_unicode_moved_cross_route() {
        let area = Rect::new(0, 0, 3, 6);
        let mut buffer = Buffer::empty(area);
        let ribbons = RibbonIndex {
            normal: Vec::new(),
            moved: vec![RibbonSpan {
                kind: RibbonKind::Moved,
                left_start: 0,
                left_end: 2,
                right_start: 3,
                right_end: 5,
            }],
        };

        crate::ui::icons::with_mode(IconMode::Unicode, || {
            render_connector_gutter(area, &mut buffer, &ribbons, 0, SideRibbonMode::Cells);
        });

        assert_eq!(buffer.cell((0, 0)).unwrap().symbol(), "▌");
        assert_eq!(buffer.cell((0, 1)).unwrap().symbol(), "▌");
        assert_eq!(buffer.cell((2, 3)).unwrap().symbol(), "▐");
        assert_eq!(buffer.cell((2, 4)).unwrap().symbol(), "▐");
        assert_eq!(buffer.cell((1, 0)).unwrap().symbol(), "╮");
        assert_eq!(buffer.cell((1, 1)).unwrap().symbol(), "│");
        assert_eq!(buffer.cell((1, 3)).unwrap().symbol(), "╰");
    }

    #[test]
    fn cell_connector_uses_powerline_wedges_in_nerd_mode() {
        let area = Rect::new(0, 0, 3, 4);
        let mut buffer = Buffer::empty(area);
        let ribbons = RibbonIndex {
            normal: vec![
                RibbonSpan {
                    kind: RibbonKind::Modified,
                    left_start: 0,
                    left_end: 1,
                    right_start: 0,
                    right_end: 2,
                },
                RibbonSpan {
                    kind: RibbonKind::Added,
                    left_start: 2,
                    left_end: 2,
                    right_start: 2,
                    right_end: 4,
                },
            ],
            moved: Vec::new(),
        };

        crate::ui::icons::with_mode(IconMode::Nerd, || {
            render_connector_gutter(area, &mut buffer, &ribbons, 0, SideRibbonMode::Cells);
        });

        assert_eq!(buffer.cell((1, 0)).unwrap().symbol(), WEDGE_UPPER_LEFT);
        assert_eq!(buffer.cell((1, 1)).unwrap().symbol(), WEDGE_UPPER_RIGHT);
        assert_eq!(buffer.cell((0, 2)).unwrap().symbol(), "▸");
        assert_eq!(buffer.cell((1, 2)).unwrap().symbol(), WEDGE_UPPER_RIGHT);
        assert_eq!(buffer.cell((1, 3)).unwrap().symbol(), WEDGE_LOWER_RIGHT);
    }

    #[test]
    fn connector_gutter_width_adapts_to_panel_width_and_mode() {
        assert_eq!(connector_gutter_width(120, SideRibbonMode::Cells), 3);
        assert_eq!(connector_gutter_width(80, SideRibbonMode::Cells), 3);
        assert_eq!(connector_gutter_width(50, SideRibbonMode::Cells), 1);
        assert_eq!(connector_gutter_width(120, SideRibbonMode::Classic), 1);
    }

    #[test]
    #[ignore = "manual connector gutter performance benchmark"]
    fn benchmark_connector_gutter_20k_rows() {
        use std::hint::black_box;
        use std::time::Instant;

        let mut rows = Vec::with_capacity(20_000);
        for i in 0..20_000usize {
            let row = match i % 8 {
                0..=3 => make_row(
                    SideCell::Context(format!("ctx_{i}")),
                    SideCell::Context(format!("ctx_{i}")),
                    Some(i as u64 + 1),
                    Some(i as u64 + 1),
                    Some(i),
                    Some(i),
                ),
                4 => make_row(
                    SideCell::Removed(format!("old_{i}"), Some(format!("new_{i}"))),
                    SideCell::Added(format!("new_{i}"), Some(format!("old_{i}"))),
                    Some(i as u64 + 1),
                    Some(i as u64 + 1),
                    Some(i),
                    Some(i),
                ),
                5 => make_row(
                    SideCell::Empty,
                    SideCell::Added(format!("extra_{i}"), None),
                    None,
                    Some(i as u64 + 1),
                    None,
                    Some(i),
                ),
                6 => make_row(
                    SideCell::Empty,
                    SideCell::Added(format!("pure_{i}"), None),
                    None,
                    Some(i as u64 + 1),
                    None,
                    Some(i),
                ),
                _ => make_row(
                    SideCell::Context(format!("tail_{i}")),
                    SideCell::Context(format!("tail_{i}")),
                    Some(i as u64 + 1),
                    Some(i as u64 + 1),
                    Some(i),
                    Some(i),
                ),
            };
            rows.push(row);
        }

        let t0 = Instant::now();
        let index = extract_ribbon_spans(black_box(&rows), &MovedCodeMap::empty(), 0);
        let extract_us = t0.elapsed().as_secs_f64() * 1_000_000.0;

        let area = Rect::new(0, 0, 3, 48);
        let mut buffer = Buffer::empty(area);
        let iters = 10_000usize;
        let t1 = Instant::now();
        for k in 0..iters {
            render_connector_gutter(
                area,
                &mut buffer,
                black_box(&index),
                (k * 7) % 19_900,
                SideRibbonMode::Cells,
            );
        }
        let cells_us = t1.elapsed().as_secs_f64() * 1_000_000.0 / iters as f64;

        let t2 = Instant::now();
        for k in 0..iters {
            render_connector_gutter(
                Rect::new(0, 0, 1, 48),
                &mut buffer,
                black_box(&index),
                (k * 7) % 19_900,
                SideRibbonMode::Classic,
            );
        }
        let classic_us = t2.elapsed().as_secs_f64() * 1_000_000.0 / iters as f64;

        println!(
            "20k rows ({} ribbons): extract={extract_us:.1} µs (once), render_cells={cells_us:.2} µs/frame, render_classic={classic_us:.2} µs/frame",
            index.normal.len()
        );
    }
}
