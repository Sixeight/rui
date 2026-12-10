use std::ops::Range;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::app::{App, FoldPreviewTarget};
use crate::pipeline::types::{AnnotatedDiff, AnnotatedLine, AnnotatedLineKind};

use super::super::helpers::{display_width, truncate_str};
use super::super::syntax::{
    bg_added, bg_context, bg_removed, fg_fold, fg_gutter_added, fg_gutter_removed, fg_line_number,
};
use super::MAX_PREVIEW_LINES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SidePreviewRow {
    left: Option<usize>,
    right: Option<usize>,
}

fn side_preview_rows(annotated: &AnnotatedDiff, range: Range<usize>) -> Vec<SidePreviewRow> {
    let range_end = range.end.min(annotated.lines.len());
    let mut rows = Vec::new();
    let mut index = range.start.min(range_end);

    while index < range_end {
        if let Some(block) = annotated
            .paired_blocks
            .iter()
            .find(|block| block.start == index)
        {
            let block_end = block
                .start
                .saturating_add(block.removed_count)
                .saturating_add(block.added_count)
                .min(annotated.lines.len());
            if block_end > index && block_end <= range_end {
                for offset in 0..block.removed_count.max(block.added_count) {
                    rows.push(SidePreviewRow {
                        left: (offset < block.removed_count)
                            .then_some(block.start.saturating_add(offset)),
                        right: (offset < block.added_count).then_some(
                            block
                                .start
                                .saturating_add(block.removed_count)
                                .saturating_add(offset),
                        ),
                    });
                }
                index = block_end;
                continue;
            }
        }

        let row = match annotated.lines[index].kind {
            AnnotatedLineKind::Added => SidePreviewRow {
                left: None,
                right: Some(index),
            },
            AnnotatedLineKind::Removed => SidePreviewRow {
                left: Some(index),
                right: None,
            },
            AnnotatedLineKind::Context
            | AnnotatedLineKind::Header
            | AnnotatedLineKind::HunkHeader => SidePreviewRow {
                left: Some(index),
                right: Some(index),
            },
        };
        rows.push(row);
        index += 1;
    }

    rows
}

fn side_line_number(line: &AnnotatedLine, left: bool) -> Option<u64> {
    if left { line.old_line } else { line.new_line }
}

fn side_preview_background(line: &AnnotatedLine) -> Color {
    match line.kind {
        AnnotatedLineKind::Removed => bg_removed(),
        AnnotatedLineKind::Added => bg_added(),
        _ => bg_context(),
    }
}

fn fit_preview_text(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let text = truncate_str(text, width);
    format!(
        "{text}{}",
        " ".repeat(width.saturating_sub(display_width(&text)))
    )
}

fn side_preview_cell(
    line: Option<&AnnotatedLine>,
    left: bool,
    line_number_width: usize,
    side_width: usize,
    content_width: usize,
) -> Vec<Span<'static>> {
    let Some(line) = line else {
        return vec![Span::styled(
            " ".repeat(side_width),
            Style::default().bg(bg_context()),
        )];
    };

    let (marker, marker_color) = match line.kind {
        AnnotatedLineKind::Added => ("+", fg_gutter_added()),
        AnnotatedLineKind::Removed => ("-", fg_gutter_removed()),
        _ => (" ", fg_line_number()),
    };
    let number = side_line_number(line, left)
        .map(|number| format!("{number:>line_number_width$}"))
        .unwrap_or_else(|| " ".repeat(line_number_width));
    let prefix = format!(" {marker}{number} ");
    let content = fit_preview_text(&line.content, content_width);
    let padding =
        " ".repeat(side_width.saturating_sub(display_width(&prefix) + display_width(&content)));
    let background = side_preview_background(line);

    vec![
        Span::styled(prefix, Style::default().fg(marker_color).bg(background)),
        Span::styled(
            format!("{content}{padding}"),
            Style::default()
                .fg(crate::ui::theme::palette().fold_preview_fg)
                .bg(background),
        ),
    ]
}

fn side_preview_line(
    row: SidePreviewRow,
    annotated: &AnnotatedDiff,
    line_number_width: usize,
    side_width: usize,
    content_width: usize,
) -> Line<'static> {
    let mut spans = side_preview_cell(
        row.left.and_then(|index| annotated.lines.get(index)),
        true,
        line_number_width,
        side_width,
        content_width,
    );
    spans.push(Span::styled(
        "│",
        Style::default().fg(fg_fold()).bg(bg_context()),
    ));
    spans.extend(side_preview_cell(
        row.right.and_then(|index| annotated.lines.get(index)),
        false,
        line_number_width,
        side_width,
        content_width,
    ));
    Line::from(spans)
}

fn side_preview_ellipsis_line(side_width: usize, hidden: usize) -> Line<'static> {
    let mut spans = vec![Span::styled(
        fit_preview_text(&format!(" … +{hidden} more lines …"), side_width),
        Style::default().fg(fg_fold()).bg(bg_context()),
    )];
    spans.push(Span::styled(
        "│",
        Style::default().fg(fg_fold()).bg(bg_context()),
    ));
    spans.push(Span::styled(
        " ".repeat(side_width),
        Style::default().bg(bg_context()),
    ));
    Line::from(spans)
}

pub(super) fn draw(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    target: FoldPreviewTarget,
    annotated: &AnnotatedDiff,
    range: Range<usize>,
) {
    let rows = side_preview_rows(annotated, range);
    if rows.is_empty() {
        return;
    }

    let popup_width = area.width.saturating_sub(2);
    if popup_width < 24 {
        return;
    }
    let inner_width = popup_width.saturating_sub(2) as usize;
    let side_width = inner_width.saturating_sub(1) / 2;
    if side_width < 8 {
        return;
    }

    let total_lines = rows.len();
    let max_content_lines = area.height.saturating_sub(4).min(MAX_PREVIEW_LINES as u16) as usize;
    if max_content_lines == 0 {
        return;
    }
    let mut content_lines = total_lines.min(max_content_lines);
    if total_lines > content_lines {
        content_lines = content_lines.saturating_sub(1);
    }

    let line_number_width = rows
        .iter()
        .flat_map(|row| [row.left, row.right])
        .filter_map(|index| index.and_then(|index| annotated.lines.get(index)))
        .flat_map(|line| [side_line_number(line, true), side_line_number(line, false)])
        .flatten()
        .map(|number| number.to_string().len())
        .max()
        .unwrap_or(1);
    let prefix_width = 3 + line_number_width;
    let natural_content_width = rows
        .iter()
        .flat_map(|row| [row.left, row.right])
        .filter_map(|index| index.and_then(|index| annotated.lines.get(index)))
        .map(|line| display_width(&line.content))
        .max()
        .unwrap_or(1);
    let content_width = natural_content_width.min(side_width.saturating_sub(prefix_width));

    let mut lines: Vec<Line<'static>> = rows
        .iter()
        .take(content_lines)
        .map(|row| {
            side_preview_line(
                *row,
                annotated,
                line_number_width,
                side_width,
                content_width,
            )
        })
        .collect();
    if total_lines > content_lines {
        lines.push(side_preview_ellipsis_line(
            side_width,
            total_lines - content_lines,
        ));
    }

    let title = match target {
        FoldPreviewTarget::Density { .. } => " Fold Preview · density · side-by-side ",
        FoldPreviewTarget::Indent { .. } => " Fold Preview · re-indent · side-by-side ",
        FoldPreviewTarget::Adaptive { .. } => " Fold Preview · context · side-by-side ",
    };
    let popup_height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup = super::preview_popup_area(area, app, popup_width, popup_height);
    if let Some(line_index) = rows.first().and_then(|row| row.left.or(row.right))
        && let Some(line) = annotated.lines.get(line_index)
    {
        app.set_fold_preview_anchor(
            line.diff_idx,
            super::preview_content_viewport_row(area, app, popup),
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
    fn side_preview_rows_align_removed_and_added_lines() {
        let mut diff = annotated(vec![
            line(AnnotatedLineKind::Removed, 0),
            line(AnnotatedLineKind::Removed, 1),
            line(AnnotatedLineKind::Added, 2),
            line(AnnotatedLineKind::Added, 3),
        ]);
        diff.paired_blocks.push(PairedBlock {
            start: 0,
            removed_count: 2,
            added_count: 2,
        });

        assert_eq!(
            side_preview_rows(&diff, 0..4),
            vec![
                SidePreviewRow {
                    left: Some(0),
                    right: Some(2),
                },
                SidePreviewRow {
                    left: Some(1),
                    right: Some(3),
                },
            ]
        );
    }

    #[test]
    fn side_preview_line_renders_old_and_new_columns() {
        let mut diff = annotated(vec![
            line(AnnotatedLineKind::Removed, 0),
            line(AnnotatedLineKind::Added, 1),
        ]);
        diff.lines[0].old_line = Some(10);
        diff.lines[0].new_line = None;
        diff.lines[0].content = "old".to_string();
        diff.lines[1].old_line = None;
        diff.lines[1].new_line = Some(20);
        diff.lines[1].content = "new".to_string();

        let rendered: String = side_preview_line(
            SidePreviewRow {
                left: Some(0),
                right: Some(1),
            },
            &diff,
            2,
            20,
            10,
        )
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();

        assert!(rendered.contains("-10 old"));
        assert!(rendered.contains("│"));
        assert!(rendered.contains("+20 new"));
    }
}
