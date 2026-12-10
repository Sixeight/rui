use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use crate::app::{App, MovedComparison};
use crate::ui::popup::{PopupAccent, popup_help, popup_help_line};

use super::helpers::scroll_line_horizontal;
use super::syntax::{
    bg_added, bg_context, bg_removed, fg_fold, fg_line_number, find_syntax, highlight_content,
    highlight_with_word_diff,
};

pub(super) fn draw(frame: &mut Frame, app: &App, comparison: &MovedComparison) {
    let area = app.content_area(frame.area());
    frame.render_widget(Clear, area);
    let popup = Rect::new(
        area.x + 1.min(area.width),
        area.y + 1.min(area.height),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let inner_body = Rect::new(
        popup.x.saturating_add(1),
        popup.y.saturating_add(1),
        popup.width.saturating_sub(2),
        popup.height.saturating_sub(2),
    );
    let panes = Layout::default()
        .direction(if inner_body.width >= 90 {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(inner_body);
    let height = panes
        .iter()
        .map(|p| p.height.saturating_sub(2) as usize)
        .min()
        .unwrap_or(0);
    let scroll = comparison
        .scroll
        .min(comparison.rows.len().saturating_sub(height.max(1)));
    let position = format!("{}/{}", scroll + 1, comparison.rows.len().max(1));
    let help = popup_help(&[
        ("j/k", &format!("scroll {position}")),
        ("h/l", "pan"),
        ("Esc/q", "close"),
    ]);
    let accent = PopupAccent::Info.color();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .title(Line::from(Span::styled(
            " Moved Comparison · Detected Range ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )))
        .title_bottom(popup_help_line(&help).centered())
        .style(Style::default().bg(bg_context()));
    let inner = crate::ui::popup::render_popup_block(frame, popup, block);
    if inner.height < 4 || inner.width < 16 || height == 0 {
        frame.render_widget(
            Paragraph::new("Enlarge terminal · Esc close").style(crate::ui::theme::muted()),
            inner,
        );
        return;
    }
    comparison.viewport_height.set(height);
    draw_side(frame, app, comparison, panes[0], false, scroll, height);
    draw_side(frame, app, comparison, panes[1], true, scroll, height);
}

fn draw_side(
    frame: &mut Frame,
    app: &App,
    comparison: &MovedComparison,
    area: Rect,
    added: bool,
    scroll: usize,
    height: usize,
) {
    let (path, lines) = if added {
        (&comparison.after_path, &comparison.after)
    } else {
        (&comparison.before_path, &comparison.before)
    };
    let side = if added { "After RIGHT" } else { "Before LEFT" };
    let start = lines.first().map_or(0, |(n, _)| *n);
    let end = lines.last().map_or(0, |(n, _)| *n);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .title(format!(" {side} · {path}:{start}-{end} "))
        .border_style(Style::default().fg(fg_fold()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let syntax = find_syntax(path, app.syntax_set());
    let number_width = end.to_string().len();
    let content: Vec<_> = comparison
        .rows
        .iter()
        .skip(scroll)
        .take(height)
        .map(|&(before, after)| {
            let (index, partner_index, partner_lines) = if added {
                (after, before, &comparison.before)
            } else {
                (before, after, &comparison.after)
            };
            let Some(index) = index else {
                return Line::raw("");
            };
            let (number, text) = &lines[index];
            let partner = partner_index.map(|i| partner_lines[i].1.as_str());
            let changed = partner != Some(text.as_str());
            let spans = match partner {
                Some(paired) if changed => {
                    highlight_with_word_diff(text, paired, added, syntax, app, None)
                }
                _ => highlight_content(
                    text,
                    syntax,
                    app,
                    changed.then_some(if added { bg_added() } else { bg_removed() }),
                ),
            };
            let marker = if !changed {
                ' '
            } else if added {
                '+'
            } else {
                '-'
            };
            let mut out = vec![Span::styled(
                format!("{number:>number_width$} {marker} "),
                Style::default().fg(if changed {
                    crate::ui::theme::white()
                } else {
                    fg_line_number()
                }),
            )];
            out.extend(
                scroll_line_horizontal(Line::from(spans), comparison.horizontal_scroll).spans,
            );
            Line::from(out)
        })
        .collect();
    frame.render_widget(
        Paragraph::new(content).style(Style::default().bg(bg_context())),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::cell::Cell;

    fn comparison() -> MovedComparison {
        MovedComparison {
            before_path: "source.rs".into(),
            after_path: "destination.rs".into(),
            before: vec![
                (10, "    if value < 10 {".into()),
                (11, "        accept(value);".into()),
            ],
            after: vec![
                (30, "    if value < 20 {".into()),
                (31, "        accept(value);".into()),
            ],
            rows: vec![(Some(0), Some(0)), (Some(1), Some(1))],
            scroll: 0,
            horizontal_scroll: 0,
            viewport_height: Cell::new(1),
        }
    }

    #[test]
    fn moved_comparison_render_keeps_side_labels_numbers_and_emphasizes_changed_tokens() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        for (width, height) in [(140, 30), (80, 30)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw(frame, &app, &comparison()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("Before LEFT"));
            assert!(text.contains("After RIGHT"));
            assert!(text.contains("10 -     if value < 10 {"));
            assert!(text.contains("30 +     if value < 20 {"));
            assert!(buffer.content.iter().any(
                |cell| cell.symbol() == "2" && cell.bg == super::super::syntax::bg_added_emph()
            ));
            assert!(
                buffer.content.iter().any(|cell| cell.symbol() == "1"
                    && cell.bg == super::super::syntax::bg_removed_emph())
            );
            assert!(!buffer.content.iter().any(
                |cell| cell.symbol() == "a" && cell.bg == super::super::syntax::bg_added_emph()
            ));
        }
    }

    #[test]
    fn moved_comparison_render_clears_the_screen_behind_its_inset_border() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut terminal = Terminal::new(TestBackend::new(140, 20)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new("background").block(Block::bordered()),
                    frame.area(),
                );
                draw(frame, &app, &comparison());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer.content.first().unwrap().symbol(), " ");
        assert_eq!(buffer.content.last().unwrap().symbol(), " ");
    }

    #[test]
    fn moved_comparison_render_explains_when_stacked_panes_have_no_content_rows() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        for height in [8, 9] {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
            terminal
                .draw(|frame| draw(frame, &app, &comparison()))
                .unwrap();
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(text.contains("Enlarge terminal"));
        }
    }

    #[test]
    fn moved_comparison_render_handles_tiny_terminals_and_unequal_ranges() {
        let app = App::new_test(crate::local::LocalRepo {
            root: "/tmp/repo".into(),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut comparison = comparison();
        comparison.after.push((32, "    audit(value);".into()));
        comparison.rows.push((None, Some(2)));
        comparison.scroll = usize::MAX;
        for (width, height) in [(1, 1), (20, 6), (80, 20), (140, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| draw(frame, &app, &comparison))
                .unwrap();
            if height == 20 {
                let text: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect();
                assert!(text.contains("32 +     audit(value);"));
            }
        }
    }
}
