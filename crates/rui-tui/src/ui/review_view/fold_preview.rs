use std::ops::Range;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::{App, FoldPreviewTarget};
use crate::pipeline::density::density_noise_runs;
use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind};
use crate::types::DensityMode;

use super::helpers::{display_width, truncate_str};
use super::syntax::{bg_context, fg_fold, fg_gutter_added, fg_gutter_removed, fg_line_number};

const MAX_PREVIEW_LINES: usize = 8;
mod side_by_side;

fn fold_preview_range(
    annotated: &AnnotatedDiff,
    target: FoldPreviewTarget,
    density_mode: DensityMode,
) -> Option<Range<usize>> {
    match target {
        FoldPreviewTarget::Density { start, .. } => {
            let count = density_noise_runs(annotated, density_mode)
                .get(&start)
                .copied()?;
            let preview_start = if density_mode == DensityMode::Signal {
                start.saturating_add(1)
            } else {
                start
            };
            let end = start.saturating_add(count).min(annotated.lines.len());
            (preview_start < end).then_some(preview_start..end)
        }
        FoldPreviewTarget::Indent { start, .. } => {
            let block = annotated
                .paired_blocks
                .iter()
                .find(|block| block.start == start)?;
            let end = block
                .start
                .saturating_add(block.removed_count)
                .saturating_add(block.added_count)
                .min(annotated.lines.len());
            (start < end).then_some(start..end)
        }
        FoldPreviewTarget::Adaptive { start, .. } => {
            if !annotated.lines.get(start)?.is_adaptive_hidden {
                return None;
            }
            let mut end = start + 1;
            while end < annotated.lines.len() && annotated.lines[end].is_adaptive_hidden {
                end += 1;
            }
            Some(start..end)
        }
    }
}

fn target_file_index(target: FoldPreviewTarget) -> usize {
    match target {
        FoldPreviewTarget::Density { file_index, .. }
        | FoldPreviewTarget::Indent { file_index, .. }
        | FoldPreviewTarget::Adaptive { file_index, .. } => file_index,
    }
}

fn line_number(line: &AnnotatedLine) -> Option<u64> {
    match line.kind {
        AnnotatedLineKind::Removed => line.old_line,
        AnnotatedLineKind::Added => line.new_line,
        _ => line.new_line.or(line.old_line),
    }
}

fn line_marker(line: &AnnotatedLine) -> (&'static str, Color) {
    match line.kind {
        AnnotatedLineKind::Added => ("+", fg_gutter_added()),
        AnnotatedLineKind::Removed => ("-", fg_gutter_removed()),
        _ => (" ", fg_line_number()),
    }
}

fn preview_line(
    line: &AnnotatedLine,
    line_number_width: usize,
    content_width: usize,
) -> Line<'static> {
    let (marker, marker_color) = line_marker(line);
    let number = line_number(line)
        .map(|number| format!("{number:>line_number_width$}"))
        .unwrap_or_else(|| " ".repeat(line_number_width));
    let prefix = format!(" {marker}{number} ");
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(marker_color)),
        Span::styled(
            truncate_str(&line.content, content_width),
            Style::default().fg(crate::ui::theme::palette().fold_preview_fg),
        ),
    ])
}

fn preview_content_top(area: Rect, app: &App) -> u16 {
    let search_active = app.is_diff_search_editing() || !app.diff_search_query().is_empty();
    let has_subheader =
        super::helpers::app_diff_context_bar(app, area.width.saturating_sub(2) as usize).is_some();
    area.y + 2 + u16::from(has_subheader) + u16::from(search_active)
}

pub(super) fn preview_popup_area(area: Rect, app: &App, width: u16, height: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let content_top = preview_content_top(area, app);
    let cursor_y = content_top.saturating_add(
        app.diff_cursor()
            .saturating_sub(app.diff_scroll())
            .min(u16::MAX as usize) as u16,
    );
    let below = cursor_y.saturating_add(1);
    let bottom = area.y + area.height;
    let y = if below.saturating_add(height) <= bottom {
        below
    } else {
        cursor_y.saturating_sub(height)
    };
    let y = y.clamp(area.y, bottom.saturating_sub(height));
    Rect::new(x, y, width, height)
}

pub(super) fn preview_content_viewport_row(area: Rect, app: &App, popup: Rect) -> usize {
    let content_top = preview_content_top(area, app);
    popup.y.saturating_add(1).saturating_sub(content_top) as usize
}

pub(super) fn draw_fold_preview(frame: &mut Frame, app: &App, area: Rect) {
    let Some(target) = app.fold_preview_target() else {
        return;
    };
    let file_index = target_file_index(target);
    if file_index != app.diff_file_index() || area.width < 12 || area.height < 5 {
        return;
    }
    let Some((annotated, _)) = app.get_or_compute_cached_annotation_bundle(file_index) else {
        return;
    };
    let Some(range) = fold_preview_range(&annotated, target, app.density_mode()) else {
        return;
    };
    if app.renders_side_by_side(area.width) {
        side_by_side::draw(frame, app, area, target, &annotated, range);
        return;
    }

    let total_lines = range.len();
    let max_content_lines = area.height.saturating_sub(4).min(MAX_PREVIEW_LINES as u16) as usize;
    if max_content_lines == 0 {
        return;
    }
    let mut content_lines = total_lines.min(max_content_lines);
    if total_lines > content_lines {
        content_lines = content_lines.saturating_sub(1);
    }
    let line_number_width = range
        .clone()
        .filter_map(|idx| line_number(&annotated.lines[idx]))
        .map(|line| line.to_string().len())
        .max()
        .unwrap_or(1);
    let prefix_width = 3 + line_number_width;
    let max_width = area.width.saturating_sub(4) as usize;
    let natural_content_width = range
        .clone()
        .map(|idx| display_width(&annotated.lines[idx].content))
        .max()
        .unwrap_or(1);
    let content_width = natural_content_width.min(max_width.saturating_sub(prefix_width));
    let popup_width = (prefix_width + content_width + 4)
        .max(24)
        .min(area.width.saturating_sub(2) as usize) as u16;
    if popup_width < 8 {
        return;
    }

    let mut lines: Vec<Line<'static>> = range
        .clone()
        .take(content_lines)
        .map(|idx| preview_line(&annotated.lines[idx], line_number_width, content_width))
        .collect();
    if total_lines > content_lines {
        let hidden = total_lines - content_lines;
        let text = format!(" … +{hidden} more lines …");
        lines.push(Line::from(Span::styled(
            truncate_str(&text, popup_width.saturating_sub(2) as usize),
            Style::default().fg(fg_fold()),
        )));
    }

    let title = match target {
        FoldPreviewTarget::Density { .. } => " Fold Preview · density ",
        FoldPreviewTarget::Indent { .. } => " Fold Preview · re-indent ",
        FoldPreviewTarget::Adaptive { .. } => " Fold Preview · context ",
    };
    let popup_height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup = preview_popup_area(area, app, popup_width, popup_height);
    if let Some(line) = annotated.lines.get(range.start) {
        app.set_fold_preview_anchor(
            line.diff_idx,
            preview_content_viewport_row(area, app, popup),
        );
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(fg_fold()))
        .title(Span::styled(
            title,
            Style::default().fg(fg_fold()).add_modifier(Modifier::BOLD),
        ));
    let inner = crate::ui::popup::render_popup_block(frame, popup, block);
    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(bg_context())),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use crate::pipeline::types::{AnnotatedLine, LineImportance, PairedBlock};

    fn line(kind: AnnotatedLineKind, index: usize) -> AnnotatedLine {
        AnnotatedLine {
            diff_idx: index,
            old_line: Some(index as u64 + 1),
            new_line: Some(index as u64 + 1),
            kind,
            content: format!("line {index}"),
            paired_content: None,
            is_moved: false,
            ci_annotations: Vec::new(),
            importance: LineImportance::Low,
            is_indent_only: false,
            is_adaptive_hidden: false,
            is_reformat_significant: false,
            is_substitution: false,
        }
    }

    fn annotated(lines: Vec<AnnotatedLine>) -> AnnotatedDiff {
        AnnotatedDiff {
            lines,
            paired_blocks: Vec::new(),
            comment_map: HashMap::new(),
            pending_map: HashMap::new(),
            substitutions: Vec::new(),
        }
    }

    #[test]
    fn density_signal_preview_excludes_the_line_already_peeked() {
        let diff = annotated(vec![
            line(AnnotatedLineKind::Added, 0),
            line(AnnotatedLineKind::Added, 1),
            line(AnnotatedLineKind::Added, 2),
        ]);

        assert_eq!(
            fold_preview_range(
                &diff,
                FoldPreviewTarget::Density {
                    file_index: 0,
                    start: 0,
                },
                DensityMode::Signal,
            ),
            Some(1..3)
        );
    }

    #[test]
    fn adaptive_preview_covers_only_the_contiguous_hidden_run() {
        let mut diff = annotated(vec![
            line(AnnotatedLineKind::Context, 0),
            line(AnnotatedLineKind::Context, 1),
            line(AnnotatedLineKind::Context, 2),
            line(AnnotatedLineKind::Added, 3),
        ]);
        diff.lines[1].is_adaptive_hidden = true;
        diff.lines[2].is_adaptive_hidden = true;

        assert_eq!(
            fold_preview_range(
                &diff,
                FoldPreviewTarget::Adaptive {
                    file_index: 0,
                    start: 1,
                },
                DensityMode::Normal,
            ),
            Some(1..3)
        );
    }

    #[test]
    fn indent_preview_uses_the_paired_block_range() {
        let mut diff = annotated(vec![
            line(AnnotatedLineKind::Removed, 0),
            line(AnnotatedLineKind::Added, 1),
            line(AnnotatedLineKind::Added, 2),
        ]);
        diff.paired_blocks.push(PairedBlock {
            start: 0,
            removed_count: 1,
            added_count: 2,
            aligned_rows: Vec::new(),
        });

        assert_eq!(
            fold_preview_range(
                &diff,
                FoldPreviewTarget::Indent {
                    file_index: 0,
                    start: 0,
                },
                DensityMode::Normal,
            ),
            Some(0..3)
        );
    }

    #[test]
    fn preview_popup_area_accounts_for_diff_context_bar_subheader() {
        let mut app = App::new_test(crate::local::LocalRepo {
            root: std::path::PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        app.set_diff_files_for_test(vec![
            crate::types::DiffFile::from_patch("src/handler.rs", "@@ -1,1 +1,1 @@\n+a", "modified"),
            crate::types::DiffFile::from_patch(
                "src/handler_test.rs",
                "@@ -1,1 +1,1 @@\n+b",
                "modified",
            ),
        ]);
        let area = Rect::new(0, 0, 80, 20);
        assert!(
            super::super::helpers::app_diff_context_bar(
                &app,
                area.width.saturating_sub(2) as usize
            )
            .is_some(),
            "expected diff context bar subheader to be active for counterpart pair"
        );
        app.set_diff_scroll_for_test(0);
        app.set_diff_cursor_for_test(2);

        // Border (1) + header (1) + subheader (1) = content starts at y=3, so cursor row 2 is at y=5.
        // Popup placed below cursor must start at y=6 so it never covers y=5.
        let popup = preview_popup_area(area, &app, 40, 5);
        assert_eq!(popup.y, 6);
        assert_eq!(preview_content_viewport_row(area, &app, popup), 4);
    }
}
