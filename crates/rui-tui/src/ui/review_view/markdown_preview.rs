use ratatui::{
    Frame,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
};
use std::hash::{Hash, Hasher};
use std::ops::Range;

use pulldown_cmark::{Event, Parser, TagEnd};

use crate::app::App;
use crate::types::DiffFocus;

use super::helpers::wrap_line;
use super::markdown::{
    MARKDOWN_WRAP_WIDTH, is_rendered_table_line, markdown_to_lines,
    markdown_to_lines_with_highlights, set_mermaid_width,
};
use super::syntax::{
    bg_added, fg_comment_bar, fg_gutter_removed, fg_ln_cursor, fg_markdown_body, review_border,
};

#[derive(Debug, Clone)]
struct SourceBlock {
    bytes: Range<usize>,
    start_line: u64,
    end_line: u64,
}

fn is_marker_block_end(tag: TagEnd) -> bool {
    matches!(
        tag,
        TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::CodeBlock
            | TagEnd::Item
            | TagEnd::FootnoteDefinition
            | TagEnd::TableRow
    )
}

fn source_line_at(content: &str, byte: usize) -> u64 {
    content.as_bytes()[..byte.min(content.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u64
        + 1
}

fn markdown_source_blocks(content: &str) -> Vec<SourceBlock> {
    let mut blocks = Vec::new();

    for (event, range) in Parser::new_ext(content, super::markdown::md_options()).into_offset_iter()
    {
        match event {
            Event::End(tag) if is_marker_block_end(tag) => blocks.push(SourceBlock {
                bytes: range.clone(),
                start_line: source_line_at(content, range.start),
                end_line: source_line_at(content, range.end.saturating_sub(1)),
            }),
            Event::Rule => blocks.push(SourceBlock {
                bytes: range.clone(),
                start_line: source_line_at(content, range.start),
                end_line: source_line_at(content, range.end.saturating_sub(1)),
            }),
            _ => {}
        }
    }
    blocks
}

fn apply_markdown_deletion_markers(
    content: &str,
    lines: &mut [Line<'static>],
    removed_at: &[u64],
    mut build: impl FnMut(&str) -> Vec<Line<'static>>,
) {
    let blocks = markdown_source_blocks(content);
    let deletion_blocks = removed_at
        .iter()
        .filter_map(|&anchor| {
            blocks
                .iter()
                .filter(|block| block.start_line <= anchor && block.end_line >= anchor)
                .min_by_key(|block| block.bytes.len())
                .or_else(|| {
                    blocks
                        .iter()
                        .filter(|block| block.start_line > anchor)
                        .min_by_key(|block| (block.start_line, block.bytes.len()))
                })
                .or_else(|| blocks.iter().max_by_key(|block| block.end_line))
                .map(|block| block.bytes.clone())
        })
        .collect::<Vec<_>>();
    for block in &blocks {
        let deletion = deletion_blocks.contains(&block.bytes);
        if !deletion {
            continue;
        }

        let end = build(&content[..block.bytes.end]).len().min(lines.len());
        let start = if block.bytes.start == 0 {
            0
        } else {
            build(&content[..block.bytes.start]).len().min(end)
        };
        if deletion
            && let Some(line) = lines[start..end].iter_mut().find(|line| {
                line.spans
                    .iter()
                    .skip(2)
                    .any(|span| !span.content.is_empty())
            })
            && let Some(gutter) = line.spans.first_mut()
        {
            *gutter = Span::styled("− ", Style::default().fg(fg_gutter_removed()));
        }
    }
}

fn description_card_content_width(max_width: usize) -> usize {
    let padding = match max_width {
        7.. => 6,
        5..=6 => 4,
        3..=4 => 2,
        _ => 0,
    };
    max_width
        .saturating_sub(padding)
        .clamp(1, MARKDOWN_WRAP_WIDTH)
}

fn description_card_lines(lines: Vec<Line<'static>>, max_width: usize) -> Vec<Line<'static>> {
    let (gutter_text, card_bar_text) = match max_width {
        5.. => ("  ", "│ "),
        3..=4 => ("  ", ""),
        _ => ("", ""),
    };
    let gutter = Span::raw(gutter_text);
    let card_bar = Span::styled(card_bar_text, Style::default().fg(fg_comment_bar()));
    let content_width = description_card_content_width(max_width);

    lines
        .into_iter()
        .flat_map(|line| {
            if is_rendered_table_line(&line) {
                vec![line]
            } else {
                wrap_line(line, content_width)
            }
        })
        .map(|line| {
            let mut spans = vec![gutter.clone(), card_bar.clone()];
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

fn select_preview_line(mut line: Line<'static>, max_width: usize) -> Line<'static> {
    let chevron = crate::ui::icons::group_chevron(true);
    if max_width < 3 {
        return Line::from(Span::styled(chevron, Style::default().fg(fg_ln_cursor())));
    }
    if let Some(gutter) = line.spans.first_mut() {
        *gutter = Span::styled(format!("{chevron} "), Style::default().fg(fg_ln_cursor()));
    }
    line
}

pub(super) fn draw_markdown_preview(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let focused = app.diff_focus() == DiffFocus::DiffContent && !app.agent_terminal_focused();
    let border_style = review_border(focused);
    let title = format!(
        " Preview ({}) · {} ",
        app.markdown_preview_source_label(),
        app.markdown_preview_path()
    );
    let search_active = app.is_diff_search_editing() || !app.diff_search_query().is_empty();
    let content_area = super::panel::ReviewPanel {
        title: Some(Line::from(title)),
        footer: Some(crate::ui::popup::popup_help_line(
            &crate::ui::popup::popup_help(&[("vm", "source")]),
        )),
        border_style,
        header: None,
        subheader: None,
        search: search_active.then(|| super::helpers::diff_search_line(app)),
    }
    .render(frame, area)
    .content;
    if content_area.width == 0 || content_area.height == 0 {
        app.set_pr_panel_total_lines(0);
        return;
    }

    let max_w = content_area.width as usize;
    set_mermaid_width(u16::try_from(description_card_content_width(max_w)).unwrap_or(u16::MAX));

    // When inline graphics are available, render Markdown Preview files containing
    // Mermaid diagrams via `ContentBlock` + `render_image_overlays` so Mermaid
    // diagrams display as crisp Retina SVGs.
    if crate::rich::mermaid_images_enabled()
        && app
            .markdown_preview_content()
            .to_ascii_lowercase()
            .contains("mermaid")
    {
        draw_markdown_preview_with_mermaid_images(frame, app, area, content_area, focused);
        return;
    }
    let changes = app
        .diff_files()
        .get(app.diff_file_index())
        .map(|file| {
            if app.markdown_preview_uses_diff_source() {
                file.markdown_diff_preview_change_lines()
            } else {
                file.markdown_change_lines()
            }
        })
        .unwrap_or_default();
    let mut change_hasher = std::collections::hash_map::DefaultHasher::new();
    changes.hash(&mut change_hasher);
    let lines = app.ensure_markdown_preview_lines(max_w, change_hasher.finish(), |content| {
        let sections = app.markdown_sections(content);
        if sections.iter().any(|section| section.toggle.is_some()) {
            app.clear_markdown_details_rows();
            let mut output = Vec::new();
            for section in sections {
                if section.text.trim().is_empty() {
                    continue;
                }
                if !output.is_empty() {
                    output.extend(description_card_lines(vec![Line::default()], max_w));
                }
                let start_line = source_line_at(content, section.source.start);
                let end_line = source_line_at(content, section.source.end.saturating_sub(1));
                let added = changes
                    .added
                    .iter()
                    .filter_map(|range| {
                        let start = (*range.start()).max(start_line);
                        let end = (*range.end()).min(end_line);
                        (start <= end).then(|| start - start_line + 1..=end - start_line + 1)
                    })
                    .collect::<Vec<_>>();
                let markdown = markdown_to_lines_with_highlights(
                    &section.text,
                    fg_markdown_body(),
                    None,
                    Some((app.syntax_set(), app.theme())),
                    &added,
                    Style::default().bg(bg_added()),
                );
                let mut lines = description_card_lines(markdown, max_w);
                if let Some(key) = section.toggle {
                    app.register_markdown_details_rows(
                        output.len()..output.len() + lines.len(),
                        key,
                    );
                } else {
                    let removed = changes
                        .removed_at
                        .iter()
                        .copied()
                        .filter(|line| *line >= start_line && *line <= end_line)
                        .map(|line| line - start_line + 1)
                        .collect::<Vec<_>>();
                    apply_markdown_deletion_markers(
                        &section.text,
                        &mut lines,
                        &removed,
                        |prefix| {
                            description_card_lines(
                                markdown_to_lines(
                                    prefix,
                                    fg_markdown_body(),
                                    None,
                                    Some((app.syntax_set(), app.theme())),
                                ),
                                max_w,
                            )
                        },
                    );
                }
                output.extend(lines);
            }
            return output;
        }
        app.clear_markdown_details_rows();
        let mut markdown_lines: Vec<Line> = markdown_to_lines_with_highlights(
            content,
            fg_markdown_body(),
            None,
            Some((app.syntax_set(), app.theme())),
            &changes.added,
            Style::default().bg(bg_added()),
        );
        if markdown_lines.is_empty() {
            markdown_lines.push(Line::from(Span::styled(
                "(empty)",
                Style::default().fg(crate::ui::theme::dark_gray()),
            )));
        }
        let mut lines = description_card_lines(markdown_lines, max_w);
        apply_markdown_deletion_markers(content, &mut lines, &changes.removed_at, |prefix| {
            description_card_lines(
                markdown_to_lines(
                    prefix,
                    fg_markdown_body(),
                    None,
                    Some((app.syntax_set(), app.theme())),
                ),
                max_w,
            )
        });
        lines
    });

    app.set_pr_panel_total_lines(lines.len());

    let visible_height = content_area.height as usize;
    let max_scroll = lines.len().saturating_sub(visible_height);
    let scroll = app.diff_scroll().min(max_scroll);
    let cursor = app.diff_cursor().min(lines.len().saturating_sub(1));

    // Only materialize the visible window — scroll must stay O(viewport).
    let mut visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(visible_height)
        .cloned()
        .collect();
    if focused {
        let relative = cursor.saturating_sub(scroll);
        if relative < visible.len() {
            visible[relative] = select_preview_line(visible[relative].clone(), max_w);
        }
    }

    frame.render_widget(Paragraph::new(visible), content_area);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        lines.len(),
        visible_height,
        scroll,
        focused,
    );
}

fn draw_markdown_preview_with_mermaid_images(
    frame: &mut Frame,
    app: &App,
    area: ratatui::layout::Rect,
    content_area: ratatui::layout::Rect,
    focused: bool,
) {
    let max_w = content_area.width as usize;
    let content_width = description_card_content_width(max_w);
    let prefix_cols = match max_w {
        5.. => 4usize,
        3..=4 => 2usize,
        _ => 0usize,
    };
    let blocks = super::markdown::cached_markdown_to_content_blocks(
        app.markdown_preview_content(),
        fg_markdown_body(),
        None,
        app.comments_version(),
        Some((app.syntax_set(), app.theme())),
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut image_positions: Vec<mat::ImagePlacement> = Vec::new();
    let picker = app.image_picker_ref();

    for block in blocks {
        match block {
            super::markdown::ContentBlock::Text(line) => {
                lines.extend(description_card_lines(vec![line], max_w));
            }
            super::markdown::ContentBlock::Image { url, alt } => {
                app.request_image_fetch(&url);
                let mut cache = app.image_cache().borrow_mut();
                let (loaded, slot_rows) = match cache.get_mut(&url) {
                    Some(state) if matches!(&*state, crate::app::ImageState::Loaded(_)) => {
                        app.protect_image_for_frame(&url);
                        let rows = super::conversation::image_slot_rows_for_state(
                            Some(state),
                            u16::try_from(content_width).unwrap_or(u16::MAX),
                            picker,
                        );
                        (true, rows)
                    }
                    _ => (false, 1),
                };
                drop(cache);
                let start_row = lines.len();
                for row in 0..slot_rows {
                    let placeholder = if row == 0 && !loaded {
                        Line::from(Span::styled(
                            format!(
                                "{}{}",
                                crate::ui::icons::image_marker(),
                                if alt.is_empty() { "image" } else { &alt }
                            ),
                            Style::default().fg(crate::ui::theme::dark_gray()),
                        ))
                    } else {
                        Line::default()
                    };
                    lines.extend(description_card_lines(vec![placeholder], max_w));
                }
                if loaded {
                    image_positions.push(mat::ImagePlacement {
                        row: start_row,
                        column: prefix_cols,
                        width: content_width,
                        height: slot_rows,
                        url,
                    });
                }
            }
            super::markdown::ContentBlock::Table(table) => {
                let start_row = lines.len();
                let layout = super::table_images::layout_table(&table, content_width, app);
                lines.extend(description_card_lines(layout.lines, max_w));
                image_positions.extend(layout.images.into_iter().map(|mut img| {
                    img.row += start_row;
                    img.column += prefix_cols;
                    img
                }));
            }
            _ => {}
        }
    }

    if lines.is_empty() {
        lines.extend(description_card_lines(
            vec![Line::from(Span::styled(
                "(empty)",
                Style::default().fg(crate::ui::theme::dark_gray()),
            ))],
            max_w,
        ));
    }

    app.set_pr_panel_total_lines(lines.len());
    let visible_height = content_area.height as usize;
    let max_scroll = lines.len().saturating_sub(visible_height);
    let scroll = app.diff_scroll().min(max_scroll);
    let cursor = app.diff_cursor().min(lines.len().saturating_sub(1));

    let mut visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(visible_height)
        .cloned()
        .collect();
    if focused {
        let relative = cursor.saturating_sub(scroll);
        if relative < visible.len() {
            visible[relative] = select_preview_line(visible[relative].clone(), max_w);
        }
    }

    frame.render_widget(Paragraph::new(visible), content_area);
    super::conversation::render_image_overlays(frame, app, &image_positions, content_area, scroll);
    crate::ui::scrollbar::render_border_scrollbar(
        frame,
        area,
        lines.len(),
        visible_height,
        scroll,
        focused,
    );
}

#[cfg(test)]
mod tests {
    use super::super::markdown::cached_markdown_to_lines;
    use super::*;
    use ratatui::style::{Color, Modifier};

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn changed_markdown_block_highlights_all_rendered_lines() {
        let content = "# Unchanged\n\nA changed paragraph that wraps.";
        let markdown = markdown_to_lines_with_highlights(
            content,
            fg_markdown_body(),
            None,
            None,
            std::slice::from_ref(&(3..=3)),
            Style::default().bg(bg_added()),
        );
        let lines = description_card_lines(markdown, 18);

        let changed = lines
            .iter()
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(bg_added()))
            })
            .collect::<Vec<_>>();
        assert_eq!(changed.len(), 3);
        assert!(changed.iter().all(|line| line_text(line).contains('│')));
    }

    #[test]
    fn changed_list_item_does_not_highlight_other_items() {
        let content = "- unchanged\n- changed";
        let lines = description_card_lines(
            markdown_to_lines_with_highlights(
                content,
                fg_markdown_body(),
                None,
                None,
                std::slice::from_ref(&(2..=2)),
                Style::default().bg(bg_added()),
            ),
            40,
        );

        let highlighted = lines
            .iter()
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(bg_added()))
            })
            .map(line_text)
            .collect::<Vec<_>>();
        assert_eq!(highlighted, vec!["  │   • changed"]);
    }

    #[test]
    fn changed_table_row_does_not_highlight_other_rows() {
        let content = "| Name | Value |\n| --- | --- |\n| old | one |\n| changed | two |";
        let lines = description_card_lines(
            markdown_to_lines_with_highlights(
                content,
                fg_markdown_body(),
                None,
                None,
                std::slice::from_ref(&(4..=4)),
                Style::default().bg(bg_added()),
            ),
            80,
        );

        let highlighted = lines
            .iter()
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| span.style.bg == Some(bg_added()))
            })
            .map(line_text)
            .collect::<Vec<_>>();
        assert_eq!(highlighted.len(), 1);
        assert!(highlighted[0].contains("changed"));
        assert!(!highlighted[0].contains("old"));
    }

    #[test]
    fn deleted_markdown_line_marks_the_following_block() {
        let content = "before\n\nafter";
        let markdown = cached_markdown_to_lines(content, fg_markdown_body(), None, 0, None);
        let mut lines = description_card_lines(markdown, 30);

        apply_markdown_deletion_markers(content, &mut lines, &[3], |prefix| {
            description_card_lines(
                cached_markdown_to_lines(prefix, fg_markdown_body(), None, 0, None),
                30,
            )
        });

        assert!(
            lines
                .iter()
                .any(|line| line_text(line).starts_with("− │ after"))
        );
    }

    #[test]
    fn end_of_file_deletion_marks_the_last_block() {
        let content = "before";
        let markdown = cached_markdown_to_lines(content, fg_markdown_body(), None, 0, None);
        let mut lines = description_card_lines(markdown, 30);

        apply_markdown_deletion_markers(content, &mut lines, &[2], |prefix| {
            description_card_lines(
                cached_markdown_to_lines(prefix, fg_markdown_body(), None, 0, None),
                30,
            )
        });

        assert!(line_text(&lines[0]).starts_with("− │ before"));
    }

    #[test]
    fn deletion_in_list_marks_only_the_following_item() {
        let content = "- first\n- third";
        let markdown = cached_markdown_to_lines(content, fg_markdown_body(), None, 0, None);
        let mut lines = description_card_lines(markdown, 30);

        apply_markdown_deletion_markers(content, &mut lines, &[2], |prefix| {
            description_card_lines(
                cached_markdown_to_lines(prefix, fg_markdown_body(), None, 0, None),
                30,
            )
        });

        assert!(!line_text(&lines[0]).starts_with('−'));
        assert!(
            lines
                .iter()
                .any(|line| line_text(line).starts_with("− │   • third"))
        );
    }

    #[test]
    fn preview_lines_use_description_card_spacing() {
        let markdown = vec![Line::from(Span::styled(
            "A readable description",
            Style::default().add_modifier(Modifier::BOLD),
        ))];

        let lines = description_card_lines(markdown, 18);

        assert_eq!(lines.len(), 2);
        assert_eq!(line_text(&lines[0]), "  │ A readable d");
        assert_eq!(line_text(&lines[1]), "  │ escription");
        assert!(
            lines[0].spans[2]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }

    #[test]
    fn selected_preview_line_marks_gutter_without_replacing_markdown_background() {
        let markdown_bg = Color::Rgb(20, 30, 40);
        let lines = description_card_lines(
            vec![Line::from(Span::styled(
                "code",
                Style::default().bg(markdown_bg),
            ))],
            20,
        );

        let selected = select_preview_line(lines[0].clone(), 20);

        assert_eq!(line_text(&selected), "▸ │ code");
        assert_eq!(selected.spans[0].style.fg, Some(fg_ln_cursor()));
        assert_eq!(selected.spans.last().unwrap().style.bg, Some(markdown_bg));
    }

    #[test]
    fn preview_lines_never_exceed_narrow_viewport() {
        for width in 1..=6 {
            let lines = description_card_lines(vec![Line::from("content")], width);

            assert!(
                lines.iter().all(|line| line.width() <= width),
                "width {width} produced {lines:?}"
            );
        }
    }

    #[test]
    fn preview_markdown_wraps_at_160_columns_in_wide_viewport() {
        let lines = description_card_lines(vec![Line::from("a".repeat(161))], 220);

        assert_eq!(lines.len(), 2);
        assert_eq!(line_text(&lines[0]), format!("  │ {}", "a".repeat(160)));
        assert_eq!(line_text(&lines[1]), "  │ a");
    }

    #[test]
    fn preview_table_fits_the_card_content_width() {
        let text = format!(
            "| Name | Description |\n|---|---|\n| {} | {} |",
            "x".repeat(300),
            "y".repeat(300)
        );
        for frame_width in [220usize, 120] {
            let card_width = frame_width - 2;
            let markdown = super::super::markdown::with_mermaid_width(
                u16::try_from(description_card_content_width(card_width)).unwrap(),
                || markdown_to_lines(&text, fg_markdown_body(), None, None),
            );
            let lines = description_card_lines(markdown, card_width);
            assert!(
                lines.iter().all(|line| line.width() <= card_width - 2),
                "frame width {frame_width}: {:?}",
                lines.iter().map(Line::width).collect::<Vec<_>>()
            );
            assert!(
                lines
                    .iter()
                    .all(|line| line.width() <= MARKDOWN_WRAP_WIDTH + 4)
            );
            assert!(line_text(&lines[0]).ends_with('┐'));
            assert!(line_text(lines.last().unwrap()).ends_with('┘'));
        }
    }

    #[test]
    fn preview_does_not_wrap_a_rendered_table_row_again() {
        let table_row = format!("│ {} │", "cell text ".repeat(8));
        let lines = description_card_lines(
            vec![Line::from(Span::styled(
                table_row.clone(),
                Style::default().fg(super::super::markdown::TABLE_BORDER_FG),
            ))],
            24,
        );

        assert_eq!(lines.len(), 1);
        assert_eq!(line_text(&lines[0]), format!("  │ {table_row}"));

        let plain = description_card_lines(vec![Line::from(table_row)], 24);
        assert!(
            plain.len() > 1,
            "plain text beginning with │ must still wrap"
        );
    }

    #[test]
    fn deletion_markers_do_not_panic_when_prefix_renders_longer_than_full_doc() {
        let content = "first paragraph\n\nsecond paragraph\n";
        let mut lines = description_card_lines(vec![Line::from("short")], 20);
        apply_markdown_deletion_markers(content, &mut lines, &[3], |_prefix| {
            vec![
                Line::from("extra 1"),
                Line::from("extra 2"),
                Line::from("extra 3"),
            ]
        });
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn select_preview_line_adapts_chevron_to_nerd_mode() {
        let base = Line::from(vec![Span::raw("  "), Span::raw("hello")]);
        assert_eq!(line_text(&select_preview_line(base.clone(), 20)), "▸ hello");

        crate::ui::icons::with_mode(crate::ui::icons::IconMode::Nerd, || {
            assert_eq!(
                line_text(&select_preview_line(base.clone(), 20)),
                "\u{eab6} hello"
            );
            assert_eq!(line_text(&select_preview_line(base, 2)), "\u{eab6}");
        });
    }
}
