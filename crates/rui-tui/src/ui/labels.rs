use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::ui::popup::{PopupAccent, dim_style, popup_help, selection_marker};

pub(crate) fn draw(frame: &mut Frame, app: &App) {
    let Some(editor) = app.label_editor() else {
        return;
    };

    let visible_indices = editor.visible_indices();
    let help = if editor.searching {
        popup_help(&[("↑/↓", "move"), ("Enter/Tab", "done"), ("Esc", "clear")])
    } else {
        popup_help(&[
            ("j/k", "move"),
            ("Space", "toggle"),
            ("/", "filter"),
            ("Enter", "apply"),
            ("Esc", "cancel"),
        ])
    };

    let area = app.content_area(frame.area());
    let summary = format!("#{} — {}", editor.key.2, editor.pr_title);
    let content_max = editor
        .candidates
        .iter()
        .map(|label| label.name.width() as u16 + 10)
        .max()
        .unwrap_or(0);
    let popup_w = (help.width() as u16 + 6)
        .max(content_max)
        .max(54)
        .min(area.width.saturating_sub(4));

    let error_rows = u16::from(editor.error.is_some());
    let desired_rows = visible_indices.len().clamp(1, 14) as u16;
    let popup_h = (desired_rows + 3 + error_rows + 2).min(area.height.saturating_sub(2));

    let title = format_title(app, editor);
    let popup_area = crate::ui::popup::centered_rect(area, popup_w, popup_h);
    crate::ui::popup::dim_backdrop(frame, area, popup_area);
    let block = crate::ui::popup::popup_block(title, &help, PopupAccent::Action);
    let inner = crate::ui::popup::render_popup_block(frame, popup_area, block);
    if inner.height < 4 || inner.width < 4 {
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(error_rows),
    ])
    .split(inner);

    let fitted_summary = super::list::truncate_to_width(&summary, chunks[0].width as usize);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            fitted_summary,
            crate::ui::theme::muted(),
        ))),
        chunks[0],
    );

    let search_line = if editor.search.is_empty() && !editor.searching {
        Line::from(vec![
            crate::ui::popup::search_prompt_span(),
            Span::styled("type / to filter", dim_style()),
        ])
    } else {
        let cursor = editor.searching.then(|| editor.search.chars().count());
        let mut spans = vec![crate::ui::popup::search_prompt_span()];
        spans.extend(crate::ui::popup::input_spans(&editor.search, cursor));
        Line::from(spans)
    };
    frame.render_widget(Paragraph::new(search_line), chunks[1]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(chunks[2].width as usize),
            super::theme::separator(),
        ))),
        chunks[2],
    );

    let list_rows = chunks[3].height as usize;
    app.set_popup_list_rows(list_rows);

    if visible_indices.is_empty() {
        let empty_text = if editor.loading {
            format!("{} Loading labels…", app.spinner_frame())
        } else if !editor.search.is_empty() {
            "No matching labels".to_string()
        } else {
            "No labels in repository".to_string()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(empty_text, dim_style())),
            chunks[3],
        );
    } else {
        let selected = editor.index.min(visible_indices.len().saturating_sub(1));
        let offset = crate::ui::popup::selection_scroll_offset(
            app.popup_list_scroll(),
            selected,
            visible_indices.len(),
            list_rows,
        );
        app.set_popup_list_scroll(offset);

        let items: Vec<ListItem> = visible_indices
            .iter()
            .enumerate()
            .skip(offset)
            .take(list_rows)
            .map(|(row_index, &candidate_index)| {
                let label = &editor.candidates[candidate_index];
                let is_selected = row_index == selected;
                let is_checked = editor.selected.contains(&label.name);
                let marker = selection_marker(is_selected);
                let check = super::icons::filter_check_slot(is_checked);
                let color = super::label_color(
                    label
                        .color
                        .map_or(crate::ui::theme::dark_gray(), |(r, g, b)| {
                            Color::Rgb(r, g, b)
                        }),
                );
                let marker_style = if is_selected {
                    Style::default()
                        .fg(PopupAccent::Action.color())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let check_style = if is_checked {
                    Style::default()
                        .fg(crate::ui::theme::green())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let name_style = Style::default().fg(color).add_modifier(if is_selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
                let item = ListItem::new(Line::from(vec![
                    Span::styled(marker, marker_style),
                    Span::styled(check, check_style),
                    Span::styled("● ", Style::default().fg(color)),
                    Span::styled(label.name.clone(), name_style),
                ]));
                if is_selected {
                    item.style(Style::default().bg(crate::ui::theme::selected_row_bg()))
                } else {
                    item
                }
            })
            .collect();
        frame.render_widget(List::new(items), chunks[3]);
        super::scrollbar::render_border_scrollbar(
            frame,
            popup_area,
            visible_indices.len(),
            list_rows,
            offset,
            true,
        );
    }

    if let Some(error) = &editor.error {
        let fitted_error = super::list::truncate_to_width(error, chunks[4].width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(
                fitted_error,
                Style::default().fg(crate::ui::theme::red()),
            )),
            chunks[4],
        );
    }
}

fn format_title(app: &App, editor: &crate::app::label_editor::LabelEditorPopup) -> String {
    let mut parts = vec![format!("{} selected", editor.selected.len())];
    let (added, removed) = editor.change_counts();
    if added > 0 || removed > 0 {
        let mut diff = Vec::new();
        if added > 0 {
            diff.push(format!("+{added}"));
        }
        if removed > 0 {
            diff.push(format!("-{removed}"));
        }
        parts.push(diff.join(" "));
    }
    if editor.loading {
        parts.push(format!("{} loading", app.spinner_frame()));
    }
    format!(" Labels · {} ", parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::local::LocalRepo;
    use crate::types::{PrLabel, PullRequest};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::PathBuf;

    fn render_lines(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| crate::ui::list::draw(frame, app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn label_editor_renders_checked_labels_and_diff_counts() {
        let mut app = App::new_test(LocalRepo {
            root: PathBuf::from("/tmp/repo"),
            owner: "owner".into(),
            repo: "repo".into(),
        });
        let mut pr = PullRequest::for_test("owner", "repo", 42);
        pr.title = "Add label editing".into();
        pr.labels = vec![PrLabel {
            name: "bug".into(),
            color: Some((215, 58, 74)),
        }];
        app.set_pull_requests_for_test(vec![pr]);
        app.set_repo_labels_cache_for_test(
            ("owner".into(), "repo".into()),
            vec![
                PrLabel {
                    name: "bug".into(),
                    color: Some((215, 58, 74)),
                },
                PrLabel {
                    name: "enhancement".into(),
                    color: Some((162, 238, 239)),
                },
            ],
        );

        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('#'), KeyModifiers::NONE));
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_key_for_test(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));

        let rendered = render_lines(&app, 90, 20);
        assert!(rendered.contains("Labels · 2 selected · +1"), "{rendered}");
        assert!(rendered.contains("#42 — Add label editing"), "{rendered}");
        assert!(rendered.contains("✓ ● bug"), "{rendered}");
        assert!(rendered.contains("✓ ● enhancement"), "{rendered}");
        assert!(rendered.contains("Space toggle"), "{rendered}");
    }
}
